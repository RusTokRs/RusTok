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
                txn.execute_unprepared(
                    "ALTER TABLE channels ADD CONSTRAINT ck_channels_default_active
                     CHECK (NOT is_default OR is_active);",
                )
                .await?;
            }
            DbBackend::Sqlite => {
                // Do not silently delete a claim or change routing during migration.
                // Existing inconsistent rows require an explicit operator repair.
                for (sql, message) in [
                    (
                        "SELECT 1 FROM channels WHERE is_default = 1 AND is_active <> 1 LIMIT 1",
                        "Inactive default Channel must be repaired before migration",
                    ),
                    (
                        "SELECT 1 FROM channel_targets t WHERE t.tenant_id IS NULL OR NOT EXISTS (
                            SELECT 1 FROM channels c WHERE c.id = t.channel_id AND c.tenant_id = t.tenant_id
                         ) LIMIT 1",
                        "Invalid Channel target tenant scope must be repaired before migration",
                    ),
                ] {
                    if txn.query_one_raw(Statement::from_string(backend, sql)).await?.is_some() {
                        return Err(DbErr::Custom(message.into()));
                    }
                }
                txn.execute_unprepared(SQLITE_UP).await?;
            }
            other => {
                return Err(DbErr::Custom(format!(
                    "Unsupported Channel database: {other:?}"
                )));
            }
        }
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DbBackend::Postgres => {
                "ALTER TABLE channels DROP CONSTRAINT ck_channels_default_active;"
            }
            DbBackend::Sqlite => SQLITE_DOWN,
            other => {
                return Err(DbErr::Custom(format!(
                    "Unsupported Channel database: {other:?}"
                )));
            }
        };
        let txn = manager.get_connection().begin().await?;
        txn.execute_unprepared(sql).await?;
        txn.commit().await
    }
}

// SQLite cannot add a composite foreign key to an existing table without
// rebuilding it. These guards reproduce the existing PostgreSQL target FK's
// insert, update and parent-update checks, preserving the original delete FK.
const SQLITE_UP: &str = r#"
CREATE TRIGGER trg_channels_default_active_insert
BEFORE INSERT ON channels
WHEN NEW.is_default = 1 AND NEW.is_active <> 1
BEGIN
    SELECT RAISE(ABORT, 'ck_channels_default_active');
END;

CREATE TRIGGER trg_channels_default_active_update
BEFORE UPDATE OF is_default, is_active ON channels
WHEN NEW.is_default = 1 AND NEW.is_active <> 1
BEGIN
    SELECT RAISE(ABORT, 'ck_channels_default_active');
END;

CREATE TRIGGER trg_channel_targets_tenant_insert
BEFORE INSERT ON channel_targets
WHEN NEW.tenant_id IS NULL OR NOT EXISTS (
    SELECT 1 FROM channels c WHERE c.id = NEW.channel_id AND c.tenant_id = NEW.tenant_id
)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_targets_tenant_channel');
END;

CREATE TRIGGER trg_channel_targets_tenant_update
BEFORE UPDATE OF tenant_id, channel_id ON channel_targets
WHEN NEW.tenant_id IS NULL OR NOT EXISTS (
    SELECT 1 FROM channels c WHERE c.id = NEW.channel_id AND c.tenant_id = NEW.tenant_id
)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_targets_tenant_channel');
END;

CREATE TRIGGER trg_channels_target_parent_update
BEFORE UPDATE OF tenant_id, id ON channels
WHEN (OLD.tenant_id <> NEW.tenant_id OR OLD.id <> NEW.id)
    AND EXISTS (SELECT 1 FROM channel_targets WHERE channel_id = OLD.id)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_targets_tenant_channel');
END;
"#;

const SQLITE_DOWN: &str = r#"
DROP TRIGGER trg_channels_target_parent_update;
DROP TRIGGER trg_channel_targets_tenant_update;
DROP TRIGGER trg_channel_targets_tenant_insert;
DROP TRIGGER trg_channels_default_active_update;
DROP TRIGGER trg_channels_default_active_insert;
"#;
