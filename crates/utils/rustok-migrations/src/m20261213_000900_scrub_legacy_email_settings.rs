//! Retire the obsolete tenant email configuration without retaining secrets.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DatabaseBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        match manager.get_database_backend() {
            DatabaseBackend::Postgres | DatabaseBackend::Sqlite => {
                // The runtime never consumes these documents. Clear the complete
                // payload, including unknown historical keys, without reading it
                // into the process or changing row identity or revision metadata.
                manager
                    .get_connection()
                    .execute_unprepared(
                        "UPDATE platform_settings SET settings = '{}' WHERE category = 'email' AND settings <> '{}'",
                    )
                    .await?;
                Ok(())
            }
            backend => Err(DbErr::Custom(format!(
                "Legacy email settings cleanup does not support database backend {backend:?}"
            ))),
        }
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // This is a data-only security cleanup, not a schema change.
        // Rolling back the migration journal must never restore old secrets.
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{ConnectionTrait, Database, Statement};

    #[tokio::test]
    async fn legacy_email_settings_scrub_is_scoped_and_replay_safe() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let manager = SchemaManager::new(&db);
        crate::identity::m20250101_000001_create_tenants::Migration
            .up(&manager)
            .await
            .unwrap();
        super::super::m20260316_000001_create_platform_settings::Migration
            .up(&manager)
            .await
            .unwrap();

        db.execute_unprepared(r#"INSERT INTO tenants (id, name, slug) VALUES ('e1300000-0000-0000-0000-000000000001', 'Email scrub fixture A', 'email-scrub-fixture-a'), ('e1300000-0000-0000-0000-000000000002', 'Email scrub fixture B', 'email-scrub-fixture-b');
INSERT INTO platform_settings (id, tenant_id, category, settings, schema_version, updated_by) VALUES
('e1300000-0000-0000-0000-000000000011', 'e1300000-0000-0000-0000-000000000001', 'email', '{"smtp":{"password":"fixture-secret"},"smtpPassword":"fixture-legacy","other":{"token":"fixture-unknown"}}', 7, 'e1300000-0000-0000-0000-000000000099'),
('e1300000-0000-0000-0000-000000000012', 'e1300000-0000-0000-0000-000000000002', 'email', '{"provider":"smtp","smtp_password":"fixture-second"}', 3, NULL),
('e1300000-0000-0000-0000-000000000013', 'e1300000-0000-0000-0000-000000000001', 'general', '{"site_name":"preserve-me"}', 5, NULL);"#)
            .await
            .unwrap();

        for _ in 0..2 {
            Migration.up(&manager).await.unwrap();
            let row = db
                .query_one_raw(Statement::from_string(
                    DatabaseBackend::Sqlite,
                    r#"SELECT COUNT(*) = 3 AND SUM(CASE WHEN id = 'e1300000-0000-0000-0000-000000000011' AND category = 'email' AND settings = '{}' AND schema_version = 7 AND updated_by = 'e1300000-0000-0000-0000-000000000099' THEN 1 ELSE 0 END) = 1 AND SUM(CASE WHEN id = 'e1300000-0000-0000-0000-000000000012' AND category = 'email' AND settings = '{}' AND schema_version = 3 AND updated_by IS NULL THEN 1 ELSE 0 END) = 1 AND SUM(CASE WHEN id = 'e1300000-0000-0000-0000-000000000013' AND category = 'general' AND settings = '{"site_name":"preserve-me"}' AND schema_version = 5 THEN 1 ELSE 0 END) = 1 AS passed FROM platform_settings WHERE tenant_id IN ('e1300000-0000-0000-0000-000000000001', 'e1300000-0000-0000-0000-000000000002')"#,
                ))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.try_get::<i64>("", "passed").unwrap(), 1);
            Migration.down(&manager).await.unwrap();
            // Down does not restore secrets or remove the scrubbed rows.
            let remaining = db.query_one_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM platform_settings WHERE category = 'email' AND settings = '{}'",
            )).await.unwrap().unwrap();
            assert_eq!(remaining.try_get::<i64>("", "count").unwrap(), 2);
        }
    }
}
