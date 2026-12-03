//! Refuse cutover when retained session evidence lacks permanent digest claims.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, Statement};

#[derive(DeriveMigrationName)]
pub struct Migration;

const INVALID: &str = "
    SELECT 1 FROM session_refresh_history h
    WHERE NOT EXISTS (SELECT 1 FROM sessions s WHERE s.id = h.session_id)
       OR NOT EXISTS (
           SELECT 1 FROM auth_credential_witnesses w
           WHERE w.kind = 'session_digest' AND w.identity_key = h.token_hash
       )
    UNION ALL
    SELECT 1 FROM sessions s
    WHERE NOT EXISTS (
        SELECT 1 FROM auth_credential_witnesses w
        WHERE w.kind = 'session_digest' AND w.identity_key = s.token_hash
    )
    LIMIT 1";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        let backend = manager.get_database_backend();
        match backend {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE sessions, session_refresh_history, auth_credential_witnesses
                        IN SHARE ROW EXCLUSIVE MODE;
                     DO $$ BEGIN
                        IF row_security_active('sessions'::regclass)
                           OR row_security_active('session_refresh_history'::regclass)
                           OR row_security_active('auth_credential_witnesses'::regclass) THEN
                            RAISE EXCEPTION 'Session witness cutover requires complete visibility'
                                USING ERRCODE = '42501';
                        END IF;
                     END $$;",
                )
                .await?;
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared("UPDATE sessions SET id = id WHERE 0")
                    .await?;
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported session witness backend".into(),
                ));
            }
        }

        // Old arbitrary history inserts could have occurred after the
        // witness backfill. Do not claim a missing digest retroactively:
        // that would convert untrusted history into permanent evidence.
        if db
            .query_one_raw(Statement::from_string(backend, INVALID.to_owned()))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "session history or current digest lacks retained parent/witness; offline review required".into(),
            ));
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Session evidence cutover validation cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{
        Database, DatabaseConnection, DatabaseTransaction, TransactionTrait,
    };

    async fn tx(db: &DatabaseConnection, schema: Option<&str>) -> DatabaseTransaction {
        let tx = db.begin().await.unwrap();
        if let Some(schema) = schema {
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
        }
        tx
    }

    async fn exercise(db: &DatabaseConnection, schema: Option<&str>) {
        let t = tx(db, schema).await;
        t.execute_unprepared(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, token_hash TEXT NOT NULL);
             CREATE TABLE session_refresh_history (token_hash TEXT PRIMARY KEY, session_id TEXT NOT NULL);
             CREATE TABLE auth_credential_witnesses (kind TEXT NOT NULL, identity_key TEXT NOT NULL,
                PRIMARY KEY (kind, identity_key));
             INSERT INTO sessions VALUES ('session', 'current');
             INSERT INTO session_refresh_history VALUES ('history', 'session');
             INSERT INTO auth_credential_witnesses VALUES
                ('session_digest', 'current'), ('session_digest', 'history')"
        ).await.unwrap();
        Migration.up(&SchemaManager::new(&t)).await.unwrap();
        t.commit().await.unwrap();

        for corrupt in [
            "INSERT INTO session_refresh_history VALUES ('unwitnessed', 'session')",
            "INSERT INTO sessions VALUES ('other', 'missing-current-witness')",
            "INSERT INTO auth_credential_witnesses VALUES ('session_digest', 'orphan');
             INSERT INTO session_refresh_history VALUES ('orphan', 'missing-parent')",
            "INSERT INTO auth_credential_witnesses VALUES ('oauth_token_digest', 'wrong-kind');
             INSERT INTO session_refresh_history VALUES ('wrong-kind', 'session')",
        ] {
            let t = tx(db, schema).await;
            t.execute_unprepared(corrupt).await.unwrap();
            assert!(
                Migration.up(&SchemaManager::new(&t)).await.is_err(),
                "{corrupt}"
            );
            t.rollback().await.unwrap();
        }

        let t = tx(db, schema).await;
        Migration.up(&SchemaManager::new(&t)).await.unwrap();
        t.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn sqlite_cutover_requires_session_parent_and_digest_witnesses() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        exercise(&db, None).await;
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_cutover_requires_session_parent_and_digest_witnesses() {
        let db = Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
        let schema = format!("auth_history_witnesses_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        exercise(&db, Some(&schema)).await;
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
