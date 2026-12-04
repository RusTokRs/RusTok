use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DatabaseBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => manager
                .get_connection()
                .execute_unprepared(POSTGRES_UP)
                .await
                .map(|_| ()),
            DatabaseBackend::Sqlite => Ok(()),
            backend => Err(DbErr::Custom(format!(
                "notification tenant guard does not support database backend {backend:?}"
            ))),
        }
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // The corrected guard enforces the original schema contract and is
        // needed by older migrations that update these tables during rollback.
        Ok(())
    }
}

const POSTGRES_UP: &str = r#"
CREATE OR REPLACE FUNCTION enforce_notification_tenant_integrity()
RETURNS trigger AS $$
BEGIN
    CASE TG_TABLE_NAME
        WHEN 'notifications' THEN
            IF NEW.actor_id IS NOT NULL AND NOT EXISTS (
                SELECT 1 FROM users
                WHERE users.id = NEW.actor_id AND users.tenant_id = NEW.tenant_id
            ) THEN
                RAISE EXCEPTION 'notification actor tenant mismatch' USING ERRCODE = '23514';
            END IF;
        WHEN 'notification_fanout_items' THEN
            IF NEW.notification_id IS NOT NULL AND NOT EXISTS (
                SELECT 1 FROM notifications
                WHERE notifications.id = NEW.notification_id
                  AND notifications.tenant_id = NEW.tenant_id
            ) THEN
                RAISE EXCEPTION 'notification fanout item tenant mismatch' USING ERRCODE = '23514';
            END IF;
        ELSE
            RAISE EXCEPTION 'unexpected notification tenant guard table: %', TG_TABLE_NAME;
    END CASE;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;
"#;
