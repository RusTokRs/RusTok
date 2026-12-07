use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => DROP_POSTGRES_GUARD,
            DatabaseBackend::Sqlite => {
                "DROP TRIGGER IF EXISTS main.forum_topic_replied_visibility_insert"
            }
            backend => return Err(unsupported_backend(backend)),
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => RESTORE_POSTGRES_GUARD,
            DatabaseBackend::Sqlite if manager.has_table("sys_events").await? => {
                RESTORE_SQLITE_GUARD
            }
            DatabaseBackend::Sqlite => return Ok(()),
            backend => return Err(unsupported_backend(backend)),
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }
}

fn unsupported_backend(backend: DatabaseBackend) -> DbErr {
    DbErr::Custom(format!(
        "Forum reply publication guard retirement does not support {backend:?}"
    ))
}

// Restrict DDL to this migration's schema even when search_path also sees
// another schema's outbox. Dropping the function without CASCADE checks for
// unexpected dependencies and keeps the entire PostgreSQL step atomic.
const DROP_POSTGRES_GUARD: &str = r#"
DO $retire$
DECLARE
    owner_schema name := current_schema();
    outbox_table regclass := to_regclass(format('%I.sys_events', owner_schema));
BEGIN
    IF outbox_table IS NOT NULL THEN
        EXECUTE format('DROP TRIGGER IF EXISTS forum_01_topic_replied_visibility ON %s', outbox_table);
    END IF;
    EXECUTE format('DROP FUNCTION IF EXISTS %I.forum_filter_topic_replied_event()', owner_schema);
END;
$retire$;
"#;

// Restore the predicate from m20260713_000007, with schema-qualified references.
const RESTORE_POSTGRES_GUARD: &str = r#"
DO $restore$
DECLARE
    owner_schema name := current_schema();
    outbox_table regclass := to_regclass(format('%I.sys_events', owner_schema));
BEGIN
    IF outbox_table IS NULL THEN
        RETURN;
    END IF;

    EXECUTE format($definition$
        CREATE OR REPLACE FUNCTION %I.forum_filter_topic_replied_event()
        RETURNS trigger AS $filter$
        DECLARE
            event_reply_id uuid;
            event_tenant_id uuid;
        BEGIN
            IF NEW.event_type <> 'forum.topic.replied' THEN
                RETURN NEW;
            END IF;

            event_reply_id := NULLIF(NEW.payload #>> '{event,data,reply_id}', '')::uuid;
            event_tenant_id := NULLIF(NEW.payload ->> 'tenant_id', '')::uuid;

            IF event_reply_id IS NULL
               OR event_tenant_id IS NULL
               OR NOT EXISTS (
                   SELECT 1 FROM %I.forum_replies reply
                   WHERE reply.tenant_id = event_tenant_id
                     AND reply.id = event_reply_id
                     AND reply.status = 'approved'
               )
            THEN
                RETURN NULL;
            END IF;

            RETURN NEW;
        END;
        $filter$ LANGUAGE plpgsql
    $definition$, owner_schema, owner_schema);

    EXECUTE format('DROP TRIGGER IF EXISTS forum_01_topic_replied_visibility ON %s', outbox_table);
    EXECUTE format(
        'CREATE TRIGGER forum_01_topic_replied_visibility BEFORE INSERT ON %s
         FOR EACH ROW EXECUTE FUNCTION %I.forum_filter_topic_replied_event()',
        outbox_table, owner_schema
    );
END;
$restore$;
"#;

const RESTORE_SQLITE_GUARD: &str = r#"
CREATE TRIGGER IF NOT EXISTS main.forum_topic_replied_visibility_insert
BEFORE INSERT ON sys_events
FOR EACH ROW
WHEN NEW.event_type = 'forum.topic.replied'
 AND NOT EXISTS (
    SELECT 1
    FROM forum_replies reply
    WHERE hex(reply.id) = upper(replace(json_extract(NEW.payload, '$.event.data.reply_id'), '-', ''))
      AND hex(reply.tenant_id) = upper(replace(json_extract(NEW.payload, '$.tenant_id'), '-', ''))
      AND reply.status = 'approved'
 )
BEGIN
    SELECT RAISE(IGNORE);
END;
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, Statement, TransactionTrait};
    use uuid::Uuid;

    async fn count(db: &impl ConnectionTrait, query: &str) -> i64 {
        db.query_one_raw(Statement::from_string(db.get_database_backend(), query))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "count")
            .unwrap()
    }

    #[tokio::test]
    async fn sqlite_retires_reply_guard_preserves_other_triggers_and_restores_on_rollback() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let manager = SchemaManager::new(&db);
        Migration.up(&manager).await.unwrap();
        Migration.down(&manager).await.unwrap();
        assert!(!manager.has_table("sys_events").await.unwrap());

        db.execute_unprepared(
            "CREATE TABLE sys_events (event_type TEXT, payload TEXT);
             CREATE TABLE forum_replies (id BLOB, tenant_id BLOB, status TEXT);
             CREATE TRIGGER retain_other_trigger BEFORE INSERT ON sys_events
             WHEN NEW.event_type = 'fixture.ignored' BEGIN SELECT RAISE(IGNORE); END;",
        )
        .await
        .unwrap();
        Migration.down(&manager).await.unwrap();
        db.execute_unprepared("INSERT INTO sys_events VALUES ('forum.topic.replied', '{}')")
            .await
            .unwrap();
        assert_eq!(
            count(&db, "SELECT COUNT(*) AS count FROM sys_events").await,
            0
        );

        Migration.up(&manager).await.unwrap();
        Migration.up(&manager).await.unwrap();
        db.execute_unprepared(
            "INSERT INTO sys_events VALUES ('fixture.ignored', '{}'), ('forum.topic.replied', '{}')",
        )
        .await
        .unwrap();
        assert_eq!(
            count(&db, "SELECT COUNT(*) AS count FROM sys_events").await,
            1
        );

        Migration.down(&manager).await.unwrap();
        db.execute_unprepared("INSERT INTO sys_events VALUES ('forum.topic.replied', '{}')")
            .await
            .unwrap();
        assert_eq!(
            count(&db, "SELECT COUNT(*) AS count FROM sys_events").await,
            1
        );
    }

    #[tokio::test]
    async fn postgres_retires_reply_guard_only_in_the_migration_schema() {
        let Ok(url) = std::env::var("RUSTOK_FORUM_TEST_DATABASE_URL") else {
            tracing::info!("skipped: RUSTOK_FORUM_TEST_DATABASE_URL is unset");
            return;
        };
        let db = Database::connect(url).await.unwrap();
        let txn = db.begin().await.unwrap();
        let owner = format!("forum_retire_{}", Uuid::new_v4().simple());
        let peer = format!("forum_peer_{}", Uuid::new_v4().simple());
        txn.execute_unprepared(&format!(
            "CREATE SCHEMA {owner};
             CREATE SCHEMA {peer};
             SET LOCAL search_path TO {peer};
             CREATE TABLE sys_events (event_type TEXT, payload JSONB);
             CREATE TABLE forum_replies (id UUID, tenant_id UUID, status TEXT);"
        ))
        .await
        .unwrap();

        let manager = SchemaManager::new(&txn);
        Migration.down(&manager).await.unwrap();
        txn.execute_unprepared(&format!("SET LOCAL search_path TO {owner}, {peer}"))
            .await
            .unwrap();

        // This schema lacks Outbox. The peer's visible relation and guards
        // must survive both directions of our migration.
        Migration.up(&manager).await.unwrap();
        Migration.down(&manager).await.unwrap();
        txn.execute_unprepared(&format!(
            "CREATE TABLE {owner}.sys_events (event_type TEXT, payload JSONB);
             CREATE TABLE {owner}.forum_replies (id UUID, tenant_id UUID, status TEXT);
             INSERT INTO {peer}.sys_events VALUES ('forum.topic.replied', '{{}}');"
        ))
        .await
        .unwrap();
        assert_eq!(
            count(
                &txn,
                &format!("SELECT COUNT(*) AS count FROM {peer}.sys_events")
            )
            .await,
            0
        );

        Migration.down(&manager).await.unwrap();
        txn.execute_unprepared("INSERT INTO sys_events VALUES ('forum.topic.replied', '{}')")
            .await
            .unwrap();
        assert_eq!(
            count(&txn, "SELECT COUNT(*) AS count FROM sys_events").await,
            0
        );

        Migration.up(&manager).await.unwrap();
        Migration.up(&manager).await.unwrap();
        let function_count = count(
            &txn,
            &format!(
                "SELECT COUNT(*) AS count FROM pg_proc p
                 JOIN pg_namespace n ON n.oid = p.pronamespace
                 WHERE n.nspname = '{owner}' AND p.proname = 'forum_filter_topic_replied_event'"
            ),
        )
        .await;
        assert_eq!(function_count, 0);
        txn.execute_unprepared("INSERT INTO sys_events VALUES ('forum.topic.replied', '{}')")
            .await
            .unwrap();
        assert_eq!(
            count(&txn, "SELECT COUNT(*) AS count FROM sys_events").await,
            1
        );

        Migration.down(&manager).await.unwrap();
        txn.execute_unprepared("INSERT INTO sys_events VALUES ('forum.topic.replied', '{}')")
            .await
            .unwrap();
        assert_eq!(
            count(&txn, "SELECT COUNT(*) AS count FROM sys_events").await,
            1
        );

        txn.rollback().await.unwrap();
    }
}
