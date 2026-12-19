use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, Statement, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        let txn = manager.get_connection().begin().await?;
        let column = match backend {
            DbBackend::Postgres => {
                "ALTER TABLE channel_resolution_policy_rules ADD COLUMN tenant_id UUID"
            }
            DbBackend::Sqlite => {
                "ALTER TABLE channel_resolution_policy_rules ADD COLUMN tenant_id TEXT"
            }
            other => {
                return Err(DbErr::Custom(format!(
                    "Unsupported Channel database: {other:?}"
                )));
            }
        };
        // Acquire the child-table write fence before inspecting existing data.
        txn.execute_unprepared(column).await?;
        if txn
            .query_one_raw(Statement::from_string(backend, PREFLIGHT))
            .await?
            .is_some()
        {
            return Err(DbErr::Custom(
                "Cross-tenant Channel policy rule must be repaired before migration".into(),
            ));
        }
        txn.execute_unprepared(
            "UPDATE channel_resolution_policy_rules SET tenant_id = (
                SELECT tenant_id FROM channel_resolution_policy_sets
                WHERE id = channel_resolution_policy_rules.policy_set_id
             )",
        )
        .await?;
        let sql = match backend {
            DbBackend::Postgres => POSTGRES_UP,
            _ => SQLITE_UP,
        };
        txn.execute_unprepared(sql).await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DbBackend::Postgres => POSTGRES_DOWN,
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

const PREFLIGHT: &str = r#"
SELECT 1 FROM channel_resolution_policy_rules r
WHERE NOT EXISTS (
    SELECT 1 FROM channel_resolution_policy_sets p
    JOIN channels c ON c.tenant_id = p.tenant_id
    WHERE p.id = r.policy_set_id AND c.id = r.action_channel_id
)
LIMIT 1
"#;

// Reuse the existing (tenant_id, id) unique keys introduced by the target
// and localized-name migrations. Both original single-ID cascade FKs remain.
const POSTGRES_UP: &str = r#"
ALTER TABLE channel_resolution_policy_rules
    ALTER COLUMN tenant_id SET NOT NULL,
    ADD CONSTRAINT fk_channel_rules_tenant_policy
        FOREIGN KEY (tenant_id, policy_set_id)
        REFERENCES channel_resolution_policy_sets (tenant_id, id) ON DELETE CASCADE,
    ADD CONSTRAINT fk_channel_rules_tenant_action
        FOREIGN KEY (tenant_id, action_channel_id)
        REFERENCES channels (tenant_id, id) ON DELETE CASCADE;
"#;

const POSTGRES_DOWN: &str = r#"
ALTER TABLE channel_resolution_policy_rules
    DROP CONSTRAINT fk_channel_rules_tenant_action,
    DROP CONSTRAINT fk_channel_rules_tenant_policy,
    DROP COLUMN tenant_id;
"#;

// SQLite cannot add composite FKs to an existing table. These triggers
// enforce both child checks and parent key changes, retaining delete cascades
// through the existing foreign keys.
const SQLITE_UP: &str = r#"
CREATE TRIGGER trg_channel_rules_tenant_insert
BEFORE INSERT ON channel_resolution_policy_rules
WHEN NEW.tenant_id IS NULL OR NOT EXISTS (
    SELECT 1 FROM channel_resolution_policy_sets p
    JOIN channels c ON c.tenant_id = p.tenant_id
    WHERE p.id = NEW.policy_set_id AND c.id = NEW.action_channel_id
      AND p.tenant_id = NEW.tenant_id
)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_rules_tenant_scope');
END;

CREATE TRIGGER trg_channel_rules_tenant_update
BEFORE UPDATE OF tenant_id, policy_set_id, action_channel_id ON channel_resolution_policy_rules
WHEN NEW.tenant_id IS NULL OR NOT EXISTS (
    SELECT 1 FROM channel_resolution_policy_sets p
    JOIN channels c ON c.tenant_id = p.tenant_id
    WHERE p.id = NEW.policy_set_id AND c.id = NEW.action_channel_id
      AND p.tenant_id = NEW.tenant_id
)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_rules_tenant_scope');
END;

CREATE TRIGGER trg_channel_rules_policy_parent_update
BEFORE UPDATE OF tenant_id, id ON channel_resolution_policy_sets
WHEN (OLD.tenant_id <> NEW.tenant_id OR OLD.id <> NEW.id)
    AND EXISTS (SELECT 1 FROM channel_resolution_policy_rules WHERE policy_set_id = OLD.id)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_rules_tenant_scope');
END;

CREATE TRIGGER trg_channel_rules_action_parent_update
BEFORE UPDATE OF tenant_id, id ON channels
WHEN (OLD.tenant_id <> NEW.tenant_id OR OLD.id <> NEW.id)
    AND EXISTS (SELECT 1 FROM channel_resolution_policy_rules WHERE action_channel_id = OLD.id)
BEGIN
    SELECT RAISE(ABORT, 'fk_channel_rules_tenant_scope');
END;
"#;

const SQLITE_DOWN: &str = r#"
DROP TRIGGER trg_channel_rules_action_parent_update;
DROP TRIGGER trg_channel_rules_policy_parent_update;
DROP TRIGGER trg_channel_rules_tenant_update;
DROP TRIGGER trg_channel_rules_tenant_insert;
ALTER TABLE channel_resolution_policy_rules DROP COLUMN tenant_id;
"#;
