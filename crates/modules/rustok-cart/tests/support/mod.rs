use rustok_cart::entities::{
    cart, cart_adjustment, cart_line_item, cart_line_item_marketplace_snapshot,
    cart_line_item_translation, cart_shipping_selection, cart_tax_line,
};
use rustok_core::MigrationSource;
use rustok_fulfillment::entities::{shipping_option, shipping_option_translation};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Schema};
use sea_orm_migration::SchemaManager;
use uuid::{Uuid, uuid};

pub const TEST_TENANT_ID: Uuid = uuid!("11111111-1111-1111-1111-111111111111");

pub async fn ensure_cart_schema(db: &DatabaseConnection) {
    if db.get_database_backend() != DbBackend::Sqlite {
        return;
    }

    let builder = db.get_database_backend();
    let schema = Schema::new(builder);

    create_entity_table(db, &builder, schema.create_table_from_entity(cart::Entity)).await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(cart_line_item::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(cart_line_item_translation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(cart_line_item_marketplace_snapshot::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(cart_adjustment::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(cart_tax_line::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(cart_shipping_selection::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(shipping_option::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(shipping_option_translation::Entity),
    )
    .await;
    for migration in rustok_region::RegionModule.migrations() {
        migration
            .up(&SchemaManager::new(db))
            .await
            .expect("apply Region owner migrations");
    }
    create_entity_table(db, &builder, rustok_test_host::project_table(&schema)).await;

    rustok_test_host::insert_project(db, TEST_TENANT_ID, "Test Tenant", "test-tenant", "en", None)
        .await
        .expect("failed to seed the cart project");
}

async fn create_entity_table(
    db: &DatabaseConnection,
    builder: &DbBackend,
    mut statement: sea_orm::sea_query::TableCreateStatement,
) {
    statement.if_not_exists();
    db.execute_raw(builder.build(&statement))
        .await
        .expect("failed to create cart test table");
}

/// Test fixture explicitly composes the real Fulfillment owner.
pub fn shipping_runtime(db: &DatabaseConnection) -> rustok_cart::CartShippingRuntime {
    rustok_cart::CartShippingRuntime::new(rustok_fulfillment::in_process_shipping_option_read_port(
        db.clone(),
    ))
    .with_locale_policy(Some(
        rustok_test_utils::locale_policy::fixture_channel_locale_policy(),
    ))
    .with_region_tax_policy(rustok_cart::CartRegionTaxPolicyRuntime::new(
        rustok_region::read_region_tax_policy_projection_in_tx,
    ))
    .with_tax_calculation_port(rustok_tax::in_process_tax_calculation_port())
}
