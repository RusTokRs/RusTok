#![cfg(feature = "mod-product")]

use std::time::Duration;

use rustok_core::MigrationSource;
use rustok_distribution::in_process_product_taxonomy_port;
use rustok_product::{
    CommerceError,
    services::{MoveCatalogCategoryInput, ProductCatalogSchemaService},
};
use rustok_taxonomy::{
    SyncModuleCategoryInput, TaxonomyModule, move_module_category_in_tx, sync_module_category_in_tx,
};
use rustok_test_utils::mock_transactional_event_bus;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
    TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL database"]
async fn product_move_rechecks_revision_after_taxonomy_hierarchy_writer_commits() -> TestResult<()>
{
    let url = std::env::var("RUSTOK_PRODUCT_TAXONOMY_TEST_DATABASE_URL")?;
    let owner = connect(&url).await?;
    assert_eq!(owner.get_database_backend(), DbBackend::Postgres);
    let schema = format!("product_taxonomy_{}", Uuid::new_v4().simple());
    owner
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await?;
    let result = verify_move(&url, &schema, &owner).await;
    owner
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await?;
    result
}

async fn connect(url: &str) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(url.to_owned());
    options.max_connections(1).min_connections(1);
    Ok(Database::connect(options).await?)
}

async fn verify_move(url: &str, schema: &str, owner: &DatabaseConnection) -> TestResult<()> {
    owner
        .execute_unprepared(&format!("SET search_path TO {schema}"))
        .await?;
    let migrations = SchemaManager::new(owner);
    for migration in TaxonomyModule.migrations() {
        migration.up(&migrations).await?;
    }
    // Only the live Product membership is read by this existing command until
    // stale rejection (or a confirmed no-op). Taxonomy runs its real migrations.
    owner
        .execute_unprepared(
            "CREATE TABLE catalog_categories (
            id UUID PRIMARY KEY, tenant_id UUID NOT NULL, code TEXT NOT NULL,
            kind TEXT NOT NULL, deleted_at TIMESTAMPTZ
        )",
        )
        .await?;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let child = Uuid::new_v4();
    let parent = Uuid::new_v4();
    let tx = owner.begin().await?;
    for (id, name, position) in [(child, "child", 0), (parent, "parent", 1)] {
        sync_module_category_in_tx(
            &tx,
            tenant,
            SyncModuleCategoryInput {
                category_id: id,
                module_scope: "product".into(),
                canonical_key: format!("product-category-{id}"),
                locale: "en".into(),
                name: name.into(),
                slug: name.into(),
                aliases: vec![],
                description: None,
                parent_id: None,
                position,
                icon_key: None,
                color: None,
            },
        )
        .await?;
        tx.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO catalog_categories (id, tenant_id, code, kind) VALUES ($1,$2,$3,'structural')",
            [id.into(), tenant.into(), name.into()],
        )).await?;
    }
    tx.commit().await?;

    let product_db = connect(url).await?;
    product_db
        .execute_unprepared(&format!("SET search_path TO {schema}"))
        .await?;
    let application = format!("category_move_{}", Uuid::new_v4().simple());
    product_db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config('application_name', $1, false)",
            [application.as_str().into()],
        ))
        .await?;
    let product =
        ProductCatalogSchemaService::new(product_db.clone(), mock_transactional_event_bus())
            .with_taxonomy_port(in_process_product_taxonomy_port(product_db.clone()));
    let before = product
        .category_move_snapshot(tenant, child, Some(Some(parent)))
        .await?;

    let owner_tx = owner.begin().await?;
    move_module_category_in_tx(&owner_tx, tenant, child, "product", Some(parent), 0).await?;
    let attempt = async {
        product
            .move_category(
                tenant,
                actor,
                MoveCatalogCategoryInput {
                    category_id: child,
                    expected_parent_id: before.parent_id,
                    expected_position: before.position,
                    expected_owner_revision: before.owner_revision,
                    expected_destination_parent_id: Some(parent),
                    expected_destination_sibling_ids: before.destination_sibling_ids,
                    parent_id: Some(parent),
                    position: 0,
                },
            )
            .await
    };
    let observer = connect(url).await?;
    let wait = async {
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let row = observer
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT 1 FROM pg_stat_activity WHERE application_name = $1
                     AND wait_event_type = 'Lock' AND wait_event = 'advisory'",
                        [application.as_str().into()],
                    ))
                    .await?;
                if row.is_some() {
                    return Ok::<(), sea_orm::DbErr>(());
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await;
        // Release the writer even if the wait assertion failed, so the other
        // future cannot keep the test blocked.
        owner_tx.commit().await?;
        result??;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    };
    let (result, observed) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(attempt, wait)
    })
    .await?;
    observed?;
    assert!(
        matches!(result, Err(CommerceError::Conflict(ref message)) if message.contains("owner revision changed")),
        "Product must reject the stale move after the Taxonomy commit: {result:?}"
    );

    let after = product
        .category_move_snapshot(tenant, child, Some(Some(parent)))
        .await?;
    assert_eq!(after.parent_id, Some(parent));
    assert_eq!(after.owner_revision, before.owner_revision + 1);
    let confirmed = product
        .move_category(
            tenant,
            actor,
            MoveCatalogCategoryInput {
                category_id: child,
                expected_parent_id: after.parent_id,
                expected_position: after.position,
                expected_owner_revision: after.owner_revision,
                expected_destination_parent_id: Some(parent),
                expected_destination_sibling_ids: after.destination_sibling_ids,
                parent_id: Some(parent),
                position: 0,
            },
        )
        .await?;
    assert_eq!(confirmed.parent_id, Some(parent));
    assert_eq!(
        product
            .category_move_snapshot(tenant, child, Some(Some(parent)))
            .await?
            .owner_revision,
        after.owner_revision,
        "a confirmed no-op must not advance the owner revision"
    );
    Ok(())
}
