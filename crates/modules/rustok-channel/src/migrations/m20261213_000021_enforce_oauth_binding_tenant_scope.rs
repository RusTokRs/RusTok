use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        let txn = manager.get_connection().begin().await?;
        match backend {
            DbBackend::Postgres => {
                // Fence both owners and the child before inspecting existing rows.
                // Fail fast if deployment has not drained concurrent writers.
                txn.execute_unprepared(POSTGRES_FENCE).await?;
            }
            DbBackend::Sqlite => {}
            other => {
                return Err(DbErr::Custom(format!(
                    "Unsupported Channel database: {other:?}"
                )));
            }
        }
        // Also reserve the SQLite writer before preflight. Auth's existing
        // cascade previously had no index beginning with oauth_app_id.
        txn.execute_unprepared(
            "CREATE INDEX idx_channel_oauth_apps_app_id ON channel_oauth_apps (oauth_app_id)",
        )
        .await?;
        if txn
            .query_one_raw(Statement::from_string(backend, PREFLIGHT))
            .await?
            .is_some()
        {
            return Err(DbErr::Custom(
                "Cross-tenant Channel OAuth binding must be repaired before migration".into(),
            ));
        }
        txn.execute_unprepared(match backend {
            DbBackend::Postgres => POSTGRES_UP,
            _ => SQLITE_UP,
        })
        .await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        let txn = manager.get_connection().begin().await?;
        match backend {
            DbBackend::Postgres => {
                txn.execute_unprepared(POSTGRES_FENCE).await?;
                txn.execute_unprepared(POSTGRES_DOWN).await?;
            }
            DbBackend::Sqlite => {
                txn.execute_unprepared(SQLITE_DOWN).await?;
            }
            other => {
                return Err(DbErr::Custom(format!(
                    "Unsupported Channel database: {other:?}"
                )));
            }
        }
        txn.execute_unprepared("DROP INDEX idx_channel_oauth_apps_app_id")
            .await?;
        txn.commit().await
    }
}

const POSTGRES_FENCE: &str = r#"
LOCK TABLE oauth_apps, channels IN SHARE ROW EXCLUSIVE MODE NOWAIT;
LOCK TABLE channel_oauth_apps IN ACCESS EXCLUSIVE MODE NOWAIT;
"#;

const PREFLIGHT: &str = r#"
SELECT 1 FROM channel_oauth_apps b
WHERE NOT EXISTS (
    SELECT 1 FROM channels c JOIN oauth_apps a ON a.tenant_id = c.tenant_id
    WHERE c.id = b.channel_id AND a.id = b.oauth_app_id
)
LIMIT 1
"#;

// The derived tenant is storage-only; existing owner inserts and upserts keep
// their shape. Both composite FKs enforce concurrent parent key changes using
// existing Channel and Auth unique keys, not snapshot-only trigger checks.
const POSTGRES_UP: &str = r#"
ALTER TABLE channel_oauth_apps ADD COLUMN tenant_id UUID;
UPDATE channel_oauth_apps b SET tenant_id = c.tenant_id
FROM channels c WHERE c.id = b.channel_id;
ALTER TABLE channel_oauth_apps
    ALTER COLUMN tenant_id SET NOT NULL,
    ADD CONSTRAINT fk_channel_oauth_apps_tenant_channel
        FOREIGN KEY (tenant_id, channel_id) REFERENCES channels (tenant_id, id) ON DELETE CASCADE,
    ADD CONSTRAINT fk_channel_oauth_apps_tenant_app
        FOREIGN KEY (tenant_id, oauth_app_id) REFERENCES oauth_apps (tenant_id, id) ON DELETE CASCADE;

CREATE FUNCTION channel_oauth_binding_derive_tenant() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    SELECT tenant_id INTO NEW.tenant_id FROM channels WHERE id = NEW.channel_id;
    RETURN NEW;
END;
$$;
CREATE TRIGGER trg_channel_oauth_binding_derive_tenant
BEFORE INSERT OR UPDATE OF channel_id ON channel_oauth_apps
FOR EACH ROW EXECUTE FUNCTION channel_oauth_binding_derive_tenant();
"#;

const POSTGRES_DOWN: &str = r#"
DROP TRIGGER trg_channel_oauth_binding_derive_tenant ON channel_oauth_apps;
DROP FUNCTION channel_oauth_binding_derive_tenant();
ALTER TABLE channel_oauth_apps
    DROP CONSTRAINT fk_channel_oauth_apps_tenant_app,
    DROP CONSTRAINT fk_channel_oauth_apps_tenant_channel,
    DROP COLUMN tenant_id;
"#;

// SQLite serializes writers. Equivalent guards on child and both parent keys
// preserve the original FK cascades without rebuilding the binding table.
const SQLITE_UP: &str = r#"
CREATE TRIGGER trg_channel_oauth_scope_insert
BEFORE INSERT ON channel_oauth_apps
WHEN NOT EXISTS (
    SELECT 1 FROM channels c JOIN oauth_apps a ON a.tenant_id = c.tenant_id
    WHERE c.id = NEW.channel_id AND a.id = NEW.oauth_app_id
)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_oauth_apps_tenant_scope');
END;

CREATE TRIGGER trg_channel_oauth_scope_update
BEFORE UPDATE OF channel_id, oauth_app_id ON channel_oauth_apps
WHEN NOT EXISTS (
    SELECT 1 FROM channels c JOIN oauth_apps a ON a.tenant_id = c.tenant_id
    WHERE c.id = NEW.channel_id AND a.id = NEW.oauth_app_id
)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_oauth_apps_tenant_scope');
END;

CREATE TRIGGER trg_channel_oauth_channel_parent_update
BEFORE UPDATE OF tenant_id, id ON channels
WHEN (OLD.tenant_id IS NOT NEW.tenant_id OR OLD.id IS NOT NEW.id)
    AND EXISTS (SELECT 1 FROM channel_oauth_apps WHERE channel_id = OLD.id)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_oauth_apps_tenant_scope');
END;

CREATE TRIGGER trg_channel_oauth_app_parent_update
BEFORE UPDATE OF tenant_id, id ON oauth_apps
WHEN (OLD.tenant_id IS NOT NEW.tenant_id OR OLD.id IS NOT NEW.id)
    AND EXISTS (SELECT 1 FROM channel_oauth_apps WHERE oauth_app_id = OLD.id)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_oauth_apps_tenant_scope');
END;
"#;

const SQLITE_DOWN: &str = r#"
DROP TRIGGER trg_channel_oauth_app_parent_update;
DROP TRIGGER trg_channel_oauth_channel_parent_update;
DROP TRIGGER trg_channel_oauth_scope_update;
DROP TRIGGER trg_channel_oauth_scope_insert;
"#;
