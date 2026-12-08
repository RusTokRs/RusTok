mod m20261009_000003_create_form_submissions;

use rustok_core::{MigrationDependencyDescriptor, MigrationSource};
use sea_orm_migration::MigrationTrait;

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![Box::new(
        m20261009_000003_create_form_submissions::Migration,
    )]
}

pub fn migration_dependencies() -> Vec<MigrationDependencyDescriptor> {
    Vec::new()
}

/// Canonical installed-module identity used by both the runtime and inventory.
pub const MODULE_SLUG: &str = "forms";

pub struct FormsMigrationSource;

impl MigrationSource for FormsMigrationSource {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        migration_dependencies()
    }
}

#[cfg(test)]
mod tests {
    use sea_orm_migration::prelude::*;
    use sea_orm_migration::sea_orm::{ConnectionTrait, Database};

    #[tokio::test]
    async fn forms_schema_can_be_reapplied_without_erasing_submissions() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        let schema = SchemaManager::new(&database);
        let mut migrations = super::migrations();
        assert_eq!(migrations.len(), 1);
        let migration = migrations.pop().unwrap();
        assert_eq!(migration.name(), "m20261009_000003_create_form_submissions");

        migration.up(&schema).await.unwrap();
        database.execute_unprepared(
            "INSERT INTO form_submissions (id, tenant_id, form_id, locale, payload, state, ip_hash)
             VALUES ('lead', 'tenant', 'contact', 'en', '{}', 'new', 'test')",
        ).await.unwrap();
        migration.up(&schema).await.unwrap();
        let row = database
            .query_one_raw(sea_orm_migration::sea_orm::Statement::from_string(
                sea_orm_migration::sea_orm::DbBackend::Sqlite,
                "SELECT state FROM form_submissions WHERE id = 'lead'",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<String>("", "state").unwrap(), "new");
    }
}
