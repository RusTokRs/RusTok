#[allow(clippy::duplicate_mod)]
pub mod product_media;
use rustok_cart::entities::{
    cart, cart_adjustment, cart_line_item, cart_line_item_marketplace_snapshot,
    cart_line_item_translation, cart_shipping_selection, cart_tax_line,
};
use rustok_channel::entities::{
    channel, channel_oauth_app, channel_resolution_policy_rule, channel_resolution_policy_set,
    channel_target,
};
use rustok_commerce::entities::{
    checkout_inventory_reservation, checkout_operation, checkout_order_plan,
    return_completion_command, return_completion_operation, shipping_profile,
    shipping_profile_translation,
};
use rustok_core::MigrationSource;
use rustok_customer::entities::customer;
use rustok_fulfillment::entities::{
    checkout_identity as fulfillment_checkout_identity, fulfillment, fulfillment_item,
    provider_operation as fulfillment_provider_operation, shipping_option,
    shipping_option_translation,
};
use rustok_inventory::entities::{
    inventory_item, inventory_level, reservation_item, stock_location, stock_location_translation,
};
use rustok_order::entities::{
    order, order_adjustment, order_change, order_checkout_identity, order_command_receipt,
    order_line_item, order_line_item_translation, order_return, order_return_item, order_tax_line,
};
use rustok_payment::entities::{
    payment, payment_collection, provider_operation as payment_provider_operation, refund_creation,
};
use rustok_product::entities::{
    product, product_attribute_group, product_brand, product_image, product_image_translation,
    product_tag, product_translation, product_variant, product_variant_axis,
    product_variant_axis_value, variant_translation,
};
use rustok_product::migrations::m20261116_000041_move_product_attached_localized_values::Migration as ProductAttachedValuesMigration;
use rustok_taxonomy::entities::{
    taxonomy_category_hierarchy, taxonomy_category_presentation, taxonomy_term,
    taxonomy_term_alias, taxonomy_term_route_key, taxonomy_term_translation, translation_change,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, DbBackend, Schema, Statement};
use sea_orm_migration::{MigrationTrait, SchemaManager};

pub async fn ensure_commerce_schema(db: &DatabaseConnection) {
    if db.get_database_backend() != DbBackend::Sqlite {
        return;
    }

    let manager = SchemaManager::new(db);
    rustok_inventory::migrations::migrations()
        .into_iter()
        .find(|migration| {
            migration.name() == "m20261218_000031_create_inventory_reservation_identities"
        })
        .expect("Inventory reservation identity migration is registered")
        .up(&manager)
        .await
        .expect("Inventory reservation identity schema");

    // Apply the real additive Media migration once product_images exists below;
    // using the actual migration preserves its coverage FK in SQLite fixtures.
    let builder = db.get_database_backend();
    let schema = Schema::new(builder);

    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(rustok_outbox::SysEvents),
    )
    .await;

    rustok_outbox::migration::create_owner_operation_receipts_table(&SchemaManager::new(db))
        .await
        .expect("install owner receipt table in Commerce fixture");
    rustok_outbox::migration::create_outbox_temporal_clock(&SchemaManager::new(db))
        .await
        .expect("install owner receipt clock in Commerce fixture");

    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(product::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(taxonomy_term::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(taxonomy_category_hierarchy::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(taxonomy_category_presentation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(taxonomy_term_translation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(taxonomy_term_alias::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(taxonomy_term_route_key::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(translation_change::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(product_translation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(product_variant_axis::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(product_variant_axis_value::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(product_attribute_group::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(product_variant::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(stock_location::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(stock_location_translation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(inventory_item::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(inventory_level::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(reservation_item::Entity),
    )
    .await;
    for name in [
        "m20261021_000024_create_inventory_return_restocks",
        "m20261101_000025_create_shipment_stock_proofs",
        "m20261101_000026_index_catalog_deletion_history",
        "m20261101_000027_create_inventory_source_history",
    ] {
        rustok_inventory::migrations::migrations()
            .into_iter()
            .find(|migration| migration.name() == name)
            .expect("native Inventory provenance migration is registered")
            .up(&SchemaManager::new(db))
            .await
            .expect("native Inventory provenance schema should exist");
    }

    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(variant_translation::Entity),
    )
    .await;
    for migration in rustok_region::RegionModule.migrations() {
        migration
            .up(&SchemaManager::new(db))
            .await
            .expect("apply Region owner migrations");
    }
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(shipping_profile::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(shipping_profile_translation::Entity),
    )
    .await;
    rustok_pricing::ensure_pricing_tables(db)
        .await
        .expect("failed to create pricing test tables");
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
        schema.create_table_from_entity(cart_line_item_marketplace_snapshot::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(payment_collection::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(customer::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(payment::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(refund_creation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(payment_provider_operation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(checkout_operation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(checkout_order_plan::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(checkout_inventory_reservation::Entity),
    )
    .await;
    create_entity_table(db, &builder, schema.create_table_from_entity(order::Entity)).await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(order_checkout_identity::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(order_line_item::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(order_line_item_translation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(order_adjustment::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(order_tax_line::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(order_change::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(order_return::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(order_return_item::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(order_command_receipt::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(return_completion_operation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(return_completion_command::Entity),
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
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(fulfillment::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(fulfillment_item::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(fulfillment_provider_operation::Entity),
    )
    .await;
    rustok_fulfillment::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261101_000121_enforce_provider_effect_admission")
        .expect("provider admission migration is registered")
        .up(&sea_orm_migration::SchemaManager::new(db))
        .await
        .expect("provider effect admission guard");

    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(fulfillment_checkout_identity::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(product_image::Entity),
    )
    .await;
    if !SchemaManager::new(db)
        .has_table("product_media_releases")
        .await
        .unwrap()
    {
        rustok_product::migrations::migrations()
            .iter()
            .find(|m| m.name() == "m20261018_000037_create_product_media_releases")
            .expect("migration m20261018_000037_create_product_media_releases not found")
            .up(&SchemaManager::new(db))
            .await
            .unwrap();
    }
    if !SchemaManager::new(db)
        .has_table("product_variant_axes")
        .await
        .unwrap()
    {
        rustok_product::migrations::migrations()
            .iter()
            .find(|m| m.name() == "m20261026_000038_create_variant_axes_tables")
            .expect("migration m20261026_000038_create_variant_axes_tables not found")
            .up(&SchemaManager::new(db))
            .await
            .unwrap();
    }
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(product_image_translation::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(product_tag::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(product_brand::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(channel::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(channel_target::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(channel_oauth_app::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(channel_resolution_policy_set::Entity),
    )
    .await;
    create_entity_table(
        db,
        &builder,
        schema.create_table_from_entity(channel_resolution_policy_rule::Entity),
    )
    .await;
    rustok_test_host::create_project_schema(db)
        .await
        .expect("create project schema");
    ensure_field_definition_tables(db).await;
    let migration_manager = SchemaManager::new(db);
    if !migration_manager
        .has_table("product_attached_localized_values")
        .await
        .unwrap()
    {
        db.execute_unprepared(
            "CREATE UNIQUE INDEX IF NOT EXISTS uq_products_tenant_id ON products (tenant_id, id)",
        )
        .await
        .unwrap();
        ProductAttachedValuesMigration
            .up(&migration_manager)
            .await
            .unwrap();
    }
    ensure_product_attribute_tables(db).await;
    ensure_catalog_category_tables(db).await;
    create_entity_table(db, &builder, rustok_test_host::module_table(&schema)).await;

    for sql in [
        "CREATE TABLE IF NOT EXISTS stock_location_translation_change_journal (
            change_seq INTEGER PRIMARY KEY AUTOINCREMENT,
            operation_id TEXT NOT NULL,
            tenant_id TEXT NOT NULL,
            stock_location_id TEXT NOT NULL,
            resource_revision TEXT NOT NULL,
            lifecycle TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS shipping_option_translation_change_journal (
            change_seq INTEGER PRIMARY KEY AUTOINCREMENT,
            operation_id TEXT NOT NULL,
            tenant_id TEXT NOT NULL,
            shipping_option_id TEXT NOT NULL,
            resource_revision TEXT NOT NULL,
            lifecycle TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS region_translation_change_journal (
            change_seq INTEGER PRIMARY KEY AUTOINCREMENT,
            operation_id TEXT NOT NULL,
            tenant_id TEXT NOT NULL,
            region_id TEXT NOT NULL,
            resource_revision TEXT NOT NULL,
            lifecycle TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
    ] {
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            sql.to_string(),
        ))
        .await
        .expect("failed to create translation change journal test table");
    }
}

async fn ensure_product_attribute_tables(db: &DatabaseConnection) {
    for sql in [
        "CREATE TABLE IF NOT EXISTS product_attributes (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            code TEXT NOT NULL,
            value_type TEXT NOT NULL,
            scope TEXT NOT NULL DEFAULT 'product',
            is_localized INTEGER NOT NULL DEFAULT 0,
            is_filterable INTEGER NOT NULL DEFAULT 0,
            is_searchable INTEGER NOT NULL DEFAULT 0,
            is_sortable INTEGER NOT NULL DEFAULT 0,
            is_comparable INTEGER NOT NULL DEFAULT 0,
            show_on_storefront INTEGER NOT NULL DEFAULT 1,
            show_in_admin_grid INTEGER NOT NULL DEFAULT 0,
            search_weight INTEGER NOT NULL DEFAULT 1,
            filter_display TEXT,
            facet_mode TEXT,
            position INTEGER NOT NULL DEFAULT 0,
            validation TEXT NOT NULL DEFAULT '{}',
            default_value TEXT,
            metadata TEXT NOT NULL DEFAULT '{}',
            archived_at TEXT,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS product_attribute_translations (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            attribute_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            label TEXT NOT NULL DEFAULT '',
            name TEXT NOT NULL,
            description TEXT,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS product_attribute_options (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            attribute_id TEXT NOT NULL,
            code TEXT NOT NULL,
            color_hex TEXT,
            position INTEGER NOT NULL DEFAULT 0,
            is_default INTEGER NOT NULL DEFAULT 0,
            metadata TEXT NOT NULL DEFAULT '{}',
            archived_at TEXT,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS product_attribute_option_translations (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            option_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            label TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS product_attribute_values (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            product_id TEXT NOT NULL,
            attribute_id TEXT NOT NULL,
            value_text TEXT,
            value_integer INTEGER,
            value_decimal NUMERIC,
            value_boolean BOOLEAN,
            value_date TEXT,
            value_datetime TEXT,
            value_json TEXT,
            detached_at TEXT,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE (tenant_id, product_id, attribute_id)
        )",
        "CREATE TABLE IF NOT EXISTS product_attribute_value_translations (
            id TEXT PRIMARY KEY NOT NULL,
            value_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            value_text TEXT,
            UNIQUE (value_id, locale)
        )",
        "CREATE TABLE IF NOT EXISTS product_attribute_value_options (
            tenant_id TEXT NOT NULL,
            value_id TEXT NOT NULL,
            option_id TEXT NOT NULL,
            PRIMARY KEY (value_id, option_id)
        )",
        "CREATE TABLE IF NOT EXISTS product_variant_attribute_values (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            variant_id TEXT NOT NULL,
            attribute_id TEXT NOT NULL,
            value_text TEXT,
            value_integer INTEGER,
            value_decimal NUMERIC,
            value_boolean BOOLEAN,
            value_date TEXT,
            value_datetime TEXT,
            value_json TEXT,
            detached_at TEXT,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE (tenant_id, variant_id, attribute_id)
        )",
        "CREATE TABLE IF NOT EXISTS product_variant_attribute_value_translations (
            id TEXT PRIMARY KEY NOT NULL,
            value_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            value_text TEXT,
            UNIQUE (value_id, locale)
        )",
        "CREATE TABLE IF NOT EXISTS product_variant_attribute_value_options (
            tenant_id TEXT NOT NULL,
            value_id TEXT NOT NULL,
            option_id TEXT NOT NULL,
            PRIMARY KEY (value_id, option_id)
        )",
    ] {
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            sql.to_string(),
        ))
        .await
        .expect("failed to create product attribute test table");
    }
}

async fn create_entity_table(
    db: &DatabaseConnection,
    builder: &DbBackend,
    mut statement: sea_orm::sea_query::TableCreateStatement,
) {
    statement.if_not_exists();
    db.execute_raw(builder.build(&statement))
        .await
        .expect("failed to create commerce test table");
}

async fn ensure_field_definition_tables(db: &DatabaseConnection) {
    let manager = SchemaManager::new(db);
    flex::cache_generation::create_field_definition_cache_generation_table(&manager)
        .await
        .expect("install shared Flex generation prerequisite");
    for prefix in ["product", "order"] {
        for sql in [
            format!(
                "CREATE TABLE IF NOT EXISTS {prefix}_field_definitions (
                    id TEXT PRIMARY KEY NOT NULL,
                    tenant_id TEXT NOT NULL,
                    field_key TEXT NOT NULL,
                    field_type TEXT NOT NULL,
                    label TEXT NOT NULL,
                    description TEXT NULL,
                    is_localized INTEGER NOT NULL DEFAULT 0,
                    is_required INTEGER NOT NULL DEFAULT 0,
                    default_value TEXT NULL,
                    validation TEXT NULL,
                    position INTEGER NOT NULL DEFAULT 0,
                    is_active INTEGER NOT NULL DEFAULT 1,
                    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
                )"
            ),
            format!(
                "CREATE UNIQUE INDEX IF NOT EXISTS uq_{prefix}_fd_tenant_key
                 ON {prefix}_field_definitions (tenant_id, field_key)"
            ),
            format!(
                "CREATE INDEX IF NOT EXISTS idx_{prefix}_fd_tenant_active
                 ON {prefix}_field_definitions (tenant_id, is_active)"
            ),
        ] {
            db.execute_raw(Statement::from_string(DatabaseBackend::Sqlite, sql))
                .await
                .expect("failed to create field definitions test table");
        }
        flex::cache_generation::create_field_definition_cache_generation_trigger(
            &manager,
            &format!("{prefix}_field_definitions"),
            &format!("flex_{prefix}_fixture_generation"),
        )
        .await
        .expect("install transactional Flex definition trigger");
    }

    for sql in [
        "CREATE TABLE IF NOT EXISTS flex_attached_localized_values (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            entity_type TEXT NOT NULL,
            entity_id TEXT NOT NULL,
            field_key TEXT NOT NULL,
            locale TEXT NOT NULL,
            value TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )"
        .to_string(),
        "CREATE INDEX IF NOT EXISTS idx_flex_attached_values_owner
         ON flex_attached_localized_values (tenant_id, entity_type, entity_id)"
            .to_string(),
    ] {
        db.execute_raw(Statement::from_string(DatabaseBackend::Sqlite, sql))
            .await
            .expect("failed to create attached localized values test table");
    }
}

async fn ensure_catalog_category_tables(db: &DatabaseConnection) {
    for sql in [
        "CREATE TABLE IF NOT EXISTS catalog_categories (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            code TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'structural',
            path TEXT NOT NULL DEFAULT '',
            level INTEGER NOT NULL DEFAULT 0,
            is_active INTEGER NOT NULL DEFAULT 1,
            rule_config TEXT NOT NULL DEFAULT '{}',
            metadata TEXT NOT NULL DEFAULT '{}',
            deleted_at TEXT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS catalog_category_translations (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            category_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            name TEXT NOT NULL,
            description TEXT,
            meta_title TEXT,
            meta_description TEXT,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS category_attribute_schema_assignments (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            category_id TEXT NOT NULL,
            mode TEXT NOT NULL DEFAULT 'inherit',
            schema_id TEXT NULL,
            cloned_from_category_id TEXT NULL,
            snapshot TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS category_attribute_groups (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            category_id TEXT NOT NULL,
            code TEXT NOT NULL,
            inherited_from_group_id TEXT NULL,
            position INTEGER NOT NULL DEFAULT 0,
            metadata TEXT NOT NULL DEFAULT '{}'
        )",
        "CREATE TABLE IF NOT EXISTS category_attribute_group_translations (
            id TEXT PRIMARY KEY NOT NULL,
            group_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            label TEXT NOT NULL
        )",
        "CREATE TABLE IF NOT EXISTS category_attributes (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            category_id TEXT NOT NULL,
            attribute_id TEXT NOT NULL,
            group_id TEXT NULL,
            binding_kind TEXT NOT NULL DEFAULT 'addition',
            is_required INTEGER NULL,
            is_disabled INTEGER NOT NULL DEFAULT 0,
            position INTEGER NULL,
            visibility_overrides TEXT NOT NULL DEFAULT '{}',
            validation_overrides TEXT NOT NULL DEFAULT '{}',
            variant_axis_policy TEXT NOT NULL DEFAULT 'forbidden',
            default_variant_axis INTEGER NOT NULL DEFAULT 0,
            metadata TEXT NOT NULL DEFAULT '{}'
        )",
        "CREATE TABLE IF NOT EXISTS product_attribute_schemas (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            code TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'active',
            metadata TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            archived_at TEXT NULL
        )",
        "CREATE TABLE IF NOT EXISTS product_attribute_schema_groups (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            schema_id TEXT NOT NULL,
            code TEXT NOT NULL,
            position INTEGER NOT NULL DEFAULT 0,
            metadata TEXT NOT NULL DEFAULT '{}'
        )",
        "CREATE TABLE IF NOT EXISTS product_attribute_schema_attributes (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            schema_id TEXT NOT NULL,
            attribute_id TEXT NOT NULL,
            group_id TEXT NULL,
            is_required INTEGER NOT NULL DEFAULT 0,
            is_disabled INTEGER NOT NULL DEFAULT 0,
            position INTEGER NOT NULL DEFAULT 0,
            visibility_overrides TEXT NOT NULL DEFAULT '{}',
            validation_overrides TEXT NOT NULL DEFAULT '{}',
            variant_axis_policy TEXT NOT NULL DEFAULT 'forbidden',
            default_variant_axis INTEGER NOT NULL DEFAULT 0,
            metadata TEXT NOT NULL DEFAULT '{}'
        )",
    ] {
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            sql.to_string(),
        ))
        .await
        .expect("failed to create catalog category test table");
    }
}

/// Explicit test intent/actor. Production entrypoints must use the caller's canonical context.
#[allow(dead_code)] // Shared across integration test targets in rustok-commerce.
pub fn shipment_context(tenant_id: uuid::Uuid) -> rustok_api::PortContext {
    rustok_api::PortContext::new(
        tenant_id.to_string(),
        rustok_api::PortActor::user(uuid::Uuid::new_v4().to_string()),
        "en",
        uuid::Uuid::new_v4().to_string(),
    )
    .with_idempotency_key(uuid::Uuid::new_v4().to_string())
    .with_deadline(std::time::Duration::from_secs(30))
}

#[allow(dead_code)] // Shared by Commerce tests that publish transactional events.
pub async fn ensure_commerce_schema_with_outbox(db: &DatabaseConnection) {
    rustok_outbox::SysEventsMigration
        .up(&SchemaManager::new(db))
        .await
        .expect("Commerce event tests require the complete Outbox schema");
    ensure_commerce_schema(db).await;
}

#[allow(dead_code)] // Shared by the integration targets that exercise the Outbox profile.
pub fn outbox_event_bus(
    db: &sea_orm::DatabaseConnection,
) -> rustok_core::events::TransactionalEventBus {
    rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
        rustok_outbox::OutboxTransport::new(db.clone()),
    ))
}

/// Native test fixture explicitly selects each Cart provider at the composition root.
#[allow(
    dead_code,
    reason = "shared fixture is used by payment_service_test, checkout_service_test and graphql_runtime_parity_test; other test crates compile support independently"
)]
pub fn native_cart_shipping_runtime(
    db: sea_orm::DatabaseConnection,
) -> rustok_cart::CartShippingRuntime {
    rustok_cart::CartShippingRuntime::new(rustok_fulfillment::in_process_shipping_option_read_port(
        db,
    ))
    .with_locale_policy(Some(
        rustok_test_utils::locale_policy::fixture_channel_locale_policy(),
    ))
    .with_region_tax_policy(rustok_cart::CartRegionTaxPolicyRuntime::new(
        rustok_region::read_region_tax_policy_projection_in_tx,
    ))
    .with_tax_calculation_port(rustok_tax::in_process_tax_calculation_port())
}

// Explicit native test composition. The production Commerce crate publishes
// only its generic shipment participant, never a native Fulfillment factory.
#[allow(dead_code)]
pub fn fulfillment_service(
    db: DatabaseConnection,
    order_reads: std::sync::Arc<dyn rustok_order::OrderReadPort>,
    inventory: Option<
        rustok_inventory_ports::InventoryShipmentNativePort<sea_orm::DatabaseTransaction>,
    >,
) -> rustok_fulfillment::FulfillmentService {
    rustok_fulfillment::FulfillmentService::new(db).with_shipment_stock_port(
        rustok_commerce::inventory_shipment_stock_port(order_reads, inventory),
    )
}
#[allow(dead_code)]
pub fn fulfillment_admin_command_runtime(
    db: DatabaseConnection,
    provider_registry: rustok_fulfillment::providers::FulfillmentProviderRegistry,
    order_reads: std::sync::Arc<dyn rustok_order::OrderReadPort>,
    inventory: Option<
        rustok_inventory_ports::InventoryShipmentNativePort<sea_orm::DatabaseTransaction>,
    >,
) -> rustok_fulfillment_ports::FulfillmentAdminCommandRuntime {
    rustok_fulfillment_ports::FulfillmentAdminCommandRuntime::new(
        rustok_fulfillment::in_process_fulfillment_admin_command_port_with_shipment_stock(
            db,
            provider_registry,
            rustok_commerce::inventory_shipment_stock_port(order_reads, inventory),
        ),
    )
}
