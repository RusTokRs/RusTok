use rustok_core::MigrationSource;
use rustok_test_utils::{
    assert_postgres_url,
    postgres_fixture::{PostgresDatabase, with_postgres_databases},
    unique_postgres_database_name,
};
use sea_orm::ConnectionTrait;
use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};

pub(crate) struct ProductMigrator;

impl MigratorTrait for ProductMigrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        rustok_product::migrations::migrations()
    }
}

/// Initialize Product's real owner schema in the first database of one
/// supervisor-owned group. Other database handles are independent owners and
/// remain uninitialized here. All registered children share the group's lifetime.
pub(crate) async fn with_product_postgres_databases<const N: usize, T, F, Fut>(
    prefixes: [&str; N],
    test: F,
) -> Result<T, Box<dyn std::error::Error + Send + Sync>>
where
    F: FnOnce([PostgresDatabase; N]) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, Box<dyn std::error::Error + Send + Sync>>>
        + Send
        + 'static,
    T: Send + 'static,
{
    let admin_url = std::env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")?;
    assert_postgres_url(&admin_url);
    let names = prefixes.map(unique_postgres_database_name);
    let result = with_postgres_databases(
        &admin_url,
        names.each_ref().map(String::as_str),
        move |databases| async move {
            // The shared supervisor validates a nonempty group before acquisition.
            let db = databases[0].connection();
            db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY)")
                .await?;
            let manager = SchemaManager::new(&db);
            rustok_outbox_storage::SysEventsMigration
                .up(&manager)
                .await?;
            for migration in rustok_taxonomy::TaxonomyModule.migrations() {
                migration.up(&manager).await?;
            }
            flex::cache_generation::create_field_definition_cache_generation_table(&manager)
                .await?;
            ProductMigrator::up(&db, None).await?;
            test(databases).await
        },
    )
    .await?;
    Ok(result)
}
