use super::{
    ADMIN_URL_ENV, BLUE, COLOR, LARGE, RED, SIZE, SMALL, TestResult, seed_catalog_fixture,
    with_disposable_database,
};
use rustok_api::{Patch, PortActor, PortContext};
use rustok_core::events::TransactionalEventBus;
use rustok_migrations::Migrator;
use rustok_product::{CatalogService, CommerceError};
use rustok_product_ports::{
    CreateProductInput, CreateVariantInput, ProductAttributeValueBatch, ProductAttributeValuePatch,
    ProductAttributeValuePatchValue, ProductCatalogCommandPort, ProductResponse, ProductStatus,
    ProductTranslationInput, SetVariantAxesInput, UpdateProductInput, VariantAxisInput,
    VariantAxisValueInput,
};
use rustok_taxonomy::{SyncModuleCategoryInput, sync_module_category_in_tx};
use rustok_test_utils::connect_postgres;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use sea_orm_migration::MigratorTrait;
use std::{error::Error, sync::Arc, time::Duration};
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL server"]
async fn create_and_publish_uses_variant_axis_values_without_root_duplicates() -> TestResult<()> {
    let admin_url = std::env::var(ADMIN_URL_ENV)?;
    with_disposable_database(
        &admin_url,
        "product_create_publication",
        verify_create_publication,
    )
    .await
}

async fn verify_create_publication(url: &str) -> TestResult<()> {
    let db = connect_postgres(url).await?;
    Migrator::up(&db, None).await?;
    let (tenant, fixture) = seed_catalog_fixture(&db).await?;
    let category = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT primary_category_id FROM products WHERE tenant_id = $1 AND id = $2",
            [tenant.into(), fixture.into()],
        ))
        .await?
        .ok_or("fixture category missing")?
        .try_get::<Uuid>("", "primary_category_id")?;
    let bus = TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone())));
    let catalog = CatalogService::new(db.clone(), bus.clone())
        .with_taxonomy_port(rustok_distribution::in_process_product_taxonomy_port(
            db.clone(),
        ))
        .with_pricing_port(rustok_pricing::in_process_product_pricing_port(
            db.clone(),
            bus.clone(),
        ))
        .with_inventory_port(rustok_inventory::in_process_product_inventory_port(
            db.clone(),
            bus,
        ));
    let actor = Uuid::new_v4();
    let variant = |sku: &str, color, size| CreateVariantInput {
        sku: Some(sku.into()),
        barcode: None,
        shipping_profile_slug: None,
        axis_values: vec![
            VariantAxisValueInput {
                attribute_id: COLOR,
                option_id: color,
            },
            VariantAxisValueInput {
                attribute_id: SIZE,
                option_id: size,
            },
        ],
        attribute_values: vec![],
        prices: vec![],
        inventory_quantity: 0,
        inventory_policy: "deny".into(),
        weight: None,
        weight_unit: None,
    };
    let input = CreateProductInput {
        publish: true,
        primary_category_id: Some(category),
        translations: vec![ProductTranslationInput {
            locale: "en".into(),
            title: "Published desk lamp".into(),
            handle: Some("publish-at-create".into()),
            description: None,
            meta_title: None,
            meta_description: None,
        }],
        variant_axes: vec![
            VariantAxisInput {
                attribute_id: COLOR,
                position: 0,
                allowed_option_ids: vec![RED, BLUE],
            },
            VariantAxisInput {
                attribute_id: SIZE,
                position: 1,
                allowed_option_ids: vec![SMALL, LARGE],
            },
        ],
        variants: vec![
            variant("create-red-small", RED, SMALL),
            variant("create-blue-large", BLUE, LARGE),
        ],
        ..Default::default()
    };
    let snapshot = || async {
        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT
                 (SELECT COUNT(*) FROM products WHERE tenant_id = $1) AS products,
                 (SELECT COUNT(*) FROM product_translations WHERE tenant_id = $1) AS translations,
                 (SELECT COUNT(*) FROM product_attribute_values WHERE tenant_id = $1) AS root_values,
                 (SELECT COUNT(*) FROM product_variants WHERE tenant_id = $1) AS variants,
                 (SELECT COUNT(*) FROM product_variant_axes WHERE tenant_id = $1) AS axes,
                 (SELECT COUNT(*) FROM product_variant_attribute_value_options WHERE tenant_id = $1) AS selections,
                 (SELECT COUNT(*) FROM sys_events WHERE tenant_id = $1 AND event_type = 'product.created'
                   AND payload ->> 'actor_id' = $2) AS creates,
                 (SELECT COUNT(*) FROM sys_events WHERE tenant_id = $1 AND event_type = 'product.published'
                   AND payload ->> 'actor_id' = $2) AS publishes",
            [tenant.into(), actor.to_string().into()],
        )).await?.ok_or("missing create snapshot")?;
        let mut counts = vec![];
        for label in [
            "products",
            "translations",
            "root_values",
            "variants",
            "axes",
            "selections",
            "creates",
            "publishes",
        ] {
            counts.push(row.try_get::<i64>("", label)?);
        }
        Ok::<_, Box<dyn Error + Send + Sync>>(counts)
    };
    let unchanged = snapshot().await?;
    let mut missing_axis = input.clone();
    missing_axis
        .variant_axes
        .retain(|axis| axis.attribute_id != COLOR);
    for variant in &mut missing_axis.variants {
        variant
            .axis_values
            .retain(|axis| axis.attribute_id != COLOR);
    }
    let result = catalog.create_product(tenant, actor, missing_axis).await;
    assert!(
        matches!(&result, Err(CommerceError::Validation(message)) if message.contains("required variant axes")),
        "{result:?}"
    );
    assert_eq!(snapshot().await?, unchanged);

    db.execute_unprepared(&format!(
        "UPDATE product_attributes SET scope = 'both' WHERE tenant_id = '{tenant}' AND id = '{COLOR}';"
    )).await?;
    let result = catalog.create_product(tenant, actor, input.clone()).await;
    assert!(
        matches!(&result, Err(CommerceError::Validation(message)) if message.contains("required product attributes are missing: color")),
        "{result:?}"
    );
    assert_eq!(
        snapshot().await?,
        unchanged,
        "late validation must roll back the full create"
    );
    db.execute_unprepared(&format!(
        "UPDATE product_attributes SET scope = 'variant' WHERE tenant_id = '{tenant}' AND id = '{COLOR}';"
    )).await?;

    let mut duplicate = input.clone();
    duplicate.variants[0].attribute_values = vec![ProductAttributeValueBatch {
        locale: "en".into(),
        patches: vec![ProductAttributeValuePatch {
            attribute_id: COLOR,
            value: ProductAttributeValuePatchValue::Select(BLUE),
        }],
    }];
    let result = catalog.create_product(tenant, actor, duplicate).await;
    assert!(
        matches!(&result, Err(CommerceError::Validation(message)) if message.contains("axis")),
        "{result:?}"
    );
    assert_eq!(
        snapshot().await?,
        unchanged,
        "ordinary writes may not replace the configured choice"
    );

    let context = || {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "create-publish-fixture",
        )
        .with_idempotency_key("create-and-publish")
        .with_deadline(Duration::from_secs(10))
    };
    let created =
        ProductCatalogCommandPort::create_product(&catalog, context(), input.clone()).await?;
    let replay = ProductCatalogCommandPort::create_product(&catalog, context(), input).await?;
    assert_eq!(
        serde_json::to_value(&created)?,
        serde_json::to_value(&replay)?
    );
    let saved = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT CAST(status AS TEXT) AS status, published_at IS NOT NULL AS published
          FROM products WHERE tenant_id = $1 AND id = $2",
            [tenant.into(), created.id.into()],
        ))
        .await?
        .ok_or("published Product missing")?;
    assert_eq!(saved.try_get::<String>("", "status")?, "active");
    assert!(saved.try_get::<bool>("", "published")?);
    let added = snapshot()
        .await?
        .iter()
        .zip(unchanged)
        .map(|(after, before)| after - before)
        .collect::<Vec<_>>();
    assert_eq!(added, [1, 1, 0, 2, 2, 4, 1, 1]);
    verify_category_change(&db, &catalog, tenant, actor, &created).await?;
    verify_required_axis_removal(&db, &catalog, tenant, actor, &created).await?;
    db.close().await?;
    Ok(())
}

async fn verify_category_change(
    db: &DatabaseConnection,
    catalog: &CatalogService,
    tenant: Uuid,
    actor: Uuid,
    original: &ProductResponse,
) -> TestResult<()> {
    let target = Uuid::new_v4();
    let material = Uuid::new_v4();
    let txn = db.begin().await?;
    sync_module_category_in_tx(
        &txn,
        tenant,
        SyncModuleCategoryInput {
            category_id: target,
            module_scope: "product".into(),
            canonical_key: format!("product-category-{target}"),
            locale: "en".into(),
            name: "Workshop lamps".into(),
            slug: "workshop-lamps".into(),
            aliases: vec![],
            description: None,
            parent_id: None,
            position: 1,
            icon_key: None,
            color: None,
        },
    )
    .await?;
    txn.execute_unprepared(&format!(r#"
        INSERT INTO catalog_categories (id, tenant_id, code, kind, path, level)
            VALUES ('{target}', '{tenant}', 'workshop-lamps', 'structural', 'workshop-lamps', 0);
        INSERT INTO category_attribute_schema_assignments (id, tenant_id, category_id, mode)
            VALUES (gen_random_uuid(), '{tenant}', '{target}', 'custom');
        INSERT INTO product_attributes (id, tenant_id, code, value_type, scope)
            VALUES ('{material}', '{tenant}', 'material', 'text', 'product');
        INSERT INTO category_attributes (id, tenant_id, category_id, attribute_id, is_required, variant_axis_policy)
            VALUES (gen_random_uuid(), '{tenant}', '{target}', '{COLOR}', TRUE, 'required'),
                   (gen_random_uuid(), '{tenant}', '{target}', '{SIZE}', FALSE, 'allowed'),
                   (gen_random_uuid(), '{tenant}', '{target}', '{material}', TRUE, 'forbidden');
    "#)).await?;
    txn.commit().await?;
    let move_to = |facts| UpdateProductInput {
        attribute_values: facts,
        primary_category_id: Patch::Set(target),
        vendor: Patch::Set("Verified craft".into()),
        expected_revision: Some(original.revision),
        ..Default::default()
    };
    let result = catalog
        .update_product(tenant, actor, original.id, move_to(vec![]))
        .await;
    assert!(
        matches!(&result, Err(CommerceError::Validation(message))
        if message.contains("required product attributes are missing: material")),
        "{result:?}"
    );
    let unchanged = db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT primary_category_id, vendor, revision,
             (SELECT COUNT(*) FROM sys_events WHERE tenant_id = $1 AND event_type = 'product.updated'
               AND payload ->> 'actor_id' = $3) AS updates
         FROM products WHERE tenant_id = $1 AND id = $2",
        [tenant.into(), original.id.into(), actor.to_string().into()],
    )).await?.ok_or("missing Product after refused category move")?;
    assert_eq!(
        unchanged.try_get::<Option<Uuid>>("", "primary_category_id")?,
        original.primary_category_id
    );
    assert_eq!(
        unchanged.try_get::<Option<String>>("", "vendor")?,
        original.vendor
    );
    assert_eq!(unchanged.try_get::<i32>("", "revision")?, original.revision);
    assert_eq!(unchanged.try_get::<i64>("", "updates")?, 0);

    let moved = catalog
        .update_product(
            tenant,
            actor,
            original.id,
            move_to(vec![ProductAttributeValueBatch {
                locale: "en".into(),
                patches: vec![ProductAttributeValuePatch {
                    attribute_id: material,
                    value: ProductAttributeValuePatchValue::Text("Aluminium".into()),
                }],
            }]),
        )
        .await?;
    assert_eq!(moved.primary_category_id, Some(target));
    assert_eq!(moved.vendor.as_deref(), Some("Verified craft"));
    assert_eq!(moved.status, ProductStatus::Active);
    assert_eq!(moved.published_at, original.published_at);
    let roots = db.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT attribute_id FROM product_attribute_values WHERE tenant_id = $1 AND product_id = $2",
        [tenant.into(), original.id.into()],
    )).await?;
    assert_eq!(
        roots.len(),
        1,
        "moving category must not copy SKU Color into Product"
    );
    assert_eq!(roots[0].try_get::<Uuid>("", "attribute_id")?, material);
    Ok(())
}

async fn verify_required_axis_removal(
    db: &DatabaseConnection,
    catalog: &CatalogService,
    tenant: Uuid,
    actor: Uuid,
    original: &ProductResponse,
) -> TestResult<()> {
    let axes = vec![VariantAxisInput {
        attribute_id: SIZE,
        position: 0,
        allowed_option_ids: vec![SMALL, LARGE],
    }];
    let result = catalog
        .preview_variant_axes(
            tenant,
            original.id,
            SetVariantAxesInput {
                axes: axes.clone(),
                expected_state: None,
                reassignments: vec![],
            },
        )
        .await;
    assert!(
        matches!(&result, Err(CommerceError::Validation(message)) if message.contains("required variant axes")),
        "{result:?}"
    );
    let result = catalog
        .set_variant_axes(
            tenant,
            actor,
            original.id,
            SetVariantAxesInput {
                axes,
                expected_state: Some("0".repeat(64)),
                reassignments: vec![],
            },
        )
        .await;
    assert!(
        matches!(&result, Err(CommerceError::Validation(message)) if message.contains("required variant axes")),
        "{result:?}"
    );
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM product_variants WHERE tenant_id = $1 AND product_id = $2 ORDER BY id",
            [tenant.into(), original.id.into()],
        ))
        .await?;
    let ids = rows
        .iter()
        .map(|row| row.try_get::<Uuid>("", "id"))
        .collect::<Result<Vec<_>, _>>()?;
    let mut original_ids = original
        .variants
        .iter()
        .map(|variant| variant.id)
        .collect::<Vec<_>>();
    original_ids.sort_unstable();
    assert_eq!(ids, original_ids);
    let axes = db.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT attribute_id FROM product_variant_axes WHERE tenant_id = $1 AND product_id = $2 ORDER BY attribute_id",
        [tenant.into(), original.id.into()],
    )).await?;
    let axes = axes
        .iter()
        .map(|row| row.try_get::<Uuid>("", "attribute_id"))
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(axes, [COLOR, SIZE]);
    Ok(())
}
