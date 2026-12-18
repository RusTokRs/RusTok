use super::{
    ADMIN_URL_ENV, BLUE, COLOR, LARGE, RED, SIZE, SMALL, TestResult, seed_catalog_fixture,
    with_disposable_database,
};
use rustok_api::{Patch, Permission, PortActor, PortContext, PortErrorKind};
use rustok_core::events::TransactionalEventBus;
use rustok_migrations::Migrator;
use rustok_product::{
    CatalogService, CommerceError, ProductCatalogSchemaService, ProductCatalogSchemaWritePort,
    services::{
        AttributeOptionTranslationInput, BindCategoryAttributeInput, CategoryAttributeBindingKind,
        CreateProductAttributeOptionInput,
    },
};
use rustok_product_ports::{
    CreateProductInput, CreateVariantInput, PriceInput, ProductAttributeValueBatch,
    ProductAttributeValuePatch, ProductAttributeValuePatchValue, ProductCatalogCommandPort,
    ProductResponse, ProductStatus, ProductTranslationInput, SetVariantAxesInput,
    UpdateProductInput, VariantAxesConflictKind, VariantAxisInput, VariantAxisPolicy,
    VariantAxisPolicyViolationKind, VariantAxisValueInput,
};
use rustok_taxonomy::{SyncModuleCategoryInput, sync_module_category_in_tx};
use rustok_test_utils::connect_postgres;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use sea_orm_migration::MigratorTrait;
use serde_json::{Value, json};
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
        prices: vec![PriceInput {
            currency_code: "USD".into(),
            channel_id: None,
            channel_slug: None,
            amount: 19.into(),
            compare_at_amount: None,
        }],
        inventory_quantity: 5,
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
    let replay =
        ProductCatalogCommandPort::create_product(&catalog, context(), input.clone()).await?;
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
    let moved = verify_category_change(&db, &catalog, tenant, actor, &created).await?;
    verify_required_axis_removal(&db, &catalog, tenant, actor, &moved).await?;
    verify_schema_change(&db, tenant, actor, &moved).await?;
    verify_optional_axis_removal(&db, &catalog, tenant, actor, &moved).await?;
    let collision = verify_optional_axis_collision(&catalog, tenant, actor, input.clone()).await?;
    let run_next = std::env::var("RUSTOK_PRODUCT_AXES_NEXT_BROWSER").as_deref() == Ok("1");
    let run_leptos = std::env::var("RUSTOK_PRODUCT_AXES_LEPTOS_BROWSER").as_deref() == Ok("1");
    if run_next || run_leptos {
        let mut apply_products = Vec::new();
        if std::env::var("RUSTOK_PRODUCT_AXES_APPLY_BROWSER").as_deref() == Ok("1") {
            for (host, enabled) in [("NEXT", run_next), ("LEPTOS", run_leptos)] {
                if !enabled {
                    continue;
                }
                for locale in ["EN", "RU"] {
                    let case = format!("{host}_{locale}");
                    let slug = case.to_ascii_lowercase().replace('_', "-");
                    let mut fixture = input.clone();
                    fixture.translations[0].title = format!("Safe axis fixture {case}");
                    fixture.translations[0].handle = Some(format!("safe-axis-{slug}"));
                    fixture.variants[0].sku = Some(format!("{slug}-red-small"));
                    fixture.variants[1].sku = Some(format!("{slug}-blue-large"));
                    let product = catalog.create_product(tenant, actor, fixture).await?;
                    attach_variant_images(&db, tenant, product.id).await?;
                    apply_products.push((case, product.id));
                }
            }
        }
        super::product_axes_browser::verify(
            url, &db, tenant, &collision, &apply_products, (run_next, run_leptos), (&catalog, actor),
        ).await?;
    }
    verify_draft_creator_cannot_change_shared_options(&db, &catalog, tenant, input).await?;
    db.close().await?;
    Ok(())
}

async fn verify_draft_creator_cannot_change_shared_options(
    db: &DatabaseConnection,
    catalog: &CatalogService,
    tenant: Uuid,
    mut draft: CreateProductInput,
) -> TestResult<()> {
    let option_code = "creator-permission-size";
    let actor = PortActor::user(Uuid::new_v4().to_string());
    let context = |operation: &str| {
        PortContext::new(tenant.to_string(), actor.clone(), "en", operation)
            .with_claim(Permission::PRODUCTS_READ.to_string())
            .with_claim(Permission::PRODUCTS_CREATE.to_string())
            .with_idempotency_key(operation)
            .with_deadline(Duration::from_secs(10))
    };
    let schema = ProductCatalogSchemaService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone()))),
    );
    let option = CreateProductAttributeOptionInput {
        attribute_id: SIZE,
        code: option_code.into(),
        position: 10,
        metadata: json!({}),
        translations: vec![AttributeOptionTranslationInput {
            locale: "en".into(),
            label: "Permission fixture size".into(),
        }],
    };
    let denied = ProductCatalogSchemaWritePort::create_attribute_option(
        &schema,
        context("creator-dictionary-denied"),
        option.clone(),
    )
    .await
    .expect_err("product creation must not grant shared dictionary writes");
    assert_eq!(denied.kind, PortErrorKind::Forbidden);
    assert_eq!(denied.code, "product.schema_write_forbidden");
    let stored_option = || {
        db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT id FROM product_attribute_options
             WHERE tenant_id = $1 AND attribute_id = $2 AND code = $3",
            [tenant.into(), SIZE.into(), option_code.into()],
        ))
    };
    assert!(stored_option().await?.is_none());

    draft.publish = false;
    draft.translations[0].title = "Draft by limited creator".into();
    draft.translations[0].handle = Some("draft-by-limited-creator".into());
    for (index, variant) in draft.variants.iter_mut().enumerate() {
        variant.sku = Some(format!("limited-creator-{index}"));
    }
    let saved = ProductCatalogCommandPort::create_product(
        catalog,
        context("creator-product-draft"),
        draft,
    )
    .await?;
    assert_eq!(saved.status, ProductStatus::Draft);
    assert_eq!(saved.variants.len(), 2);
    assert!(stored_option().await?.is_none());

    let allowed = ProductCatalogSchemaWritePort::create_attribute_option(
        &schema,
        context("manager-dictionary-allowed").with_claim(Permission::PRODUCTS_MANAGE.to_string()),
        option,
    )
    .await?;
    let row = stored_option().await?.ok_or("manager option did not persist")?;
    assert_eq!(row.try_get::<Uuid>("", "id")?, allowed.id);
    Ok(())
}

async fn verify_category_change(
    db: &DatabaseConnection,
    catalog: &CatalogService,
    tenant: Uuid,
    actor: Uuid,
    original: &ProductResponse,
) -> TestResult<ProductResponse> {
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
    Ok(moved)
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

async fn verify_schema_change(
    db: &DatabaseConnection,
    tenant: Uuid,
    actor: Uuid,
    published: &ProductResponse,
) -> TestResult<()> {
    let category = published
        .primary_category_id
        .ok_or("missing moved category")?;
    let finish = Uuid::new_v4();
    let cover_note = Uuid::new_v4();
    db.execute_unprepared(&format!(
        r#"
        INSERT INTO product_attributes (id, tenant_id, code, value_type, scope)
            VALUES ('{finish}', '{tenant}', 'finish', 'select', 'variant'),
                   ('{cover_note}', '{tenant}', 'cover-note', 'text', 'product');
        INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code)
            VALUES (gen_random_uuid(), '{tenant}', '{finish}', 'matte');
    "#
    ))
    .await?;
    let events =
        TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone())));
    let schema = ProductCatalogSchemaService::new(db.clone(), events).with_taxonomy_port(
        rustok_distribution::in_process_product_taxonomy_port(db.clone()),
    );
    let binding = |attribute_id, is_required, variant_axis_policy, default_variant_axis| {
        BindCategoryAttributeInput {
            category_id: category,
            attribute_id,
            is_required: Some(is_required),
            variant_axis_policy: Some(variant_axis_policy),
            default_variant_axis: Some(default_variant_axis),
            binding_kind: CategoryAttributeBindingKind::Addition,
            group_code: None,
            is_disabled: false,
            position: None,
            visibility_overrides: json!({}),
            validation_overrides: json!({}),
            metadata: json!({}),
        }
    };
    // A default hint may be added without imposing an axis on existing SKUs.
    schema
        .bind_category_attribute(
            tenant,
            actor,
            binding(finish, false, VariantAxisPolicy::Allowed, true),
        )
        .await?;
    let tightened = schema
        .bind_category_attribute(
            tenant,
            actor,
            binding(finish, false, VariantAxisPolicy::Required, true),
        )
        .await;
    assert!(
        matches!(&tightened, Err(CommerceError::VariantAxisPolicyConflict(conflict))
        if !conflict.has_more && conflict.violations.len() == 1
            && conflict.violations[0].product_id == published.id
            && conflict.violations[0].category_id == category
            && conflict.violations[0].attribute_id == finish
            && conflict.violations[0].kind == VariantAxisPolicyViolationKind::RequiredAxisMissing),
        "{tightened:?}"
    );
    let tightened = schema
        .bind_category_attribute(
            tenant,
            actor,
            binding(cover_note, true, VariantAxisPolicy::Forbidden, false),
        )
        .await;
    assert!(
        matches!(&tightened, Err(CommerceError::Validation(message))
        if message.contains("would invalidate active Products") && message.contains("cover-note")),
        "{tightened:?}"
    );
    let state = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT CAST(variant_axis_policy AS TEXT) AS policy, default_variant_axis,
             (SELECT COUNT(*) FROM category_attributes WHERE tenant_id = $1 AND category_id = $2
               AND attribute_id = $4) AS refused_bindings,
             (SELECT COUNT(*) FROM sys_events WHERE tenant_id = $1
               AND event_type = 'catalog.category.attributes_changed'
               AND payload ->> 'actor_id' = $5) AS schema_events
         FROM category_attributes WHERE tenant_id = $1 AND category_id = $2 AND attribute_id = $3",
            [
                tenant.into(),
                category.into(),
                finish.into(),
                cover_note.into(),
                actor.to_string().into(),
            ],
        ))
        .await?
        .ok_or("missing allowed Finish policy")?;
    assert_eq!(state.try_get::<String>("", "policy")?, "allowed");
    assert!(state.try_get::<bool>("", "default_variant_axis")?);
    assert_eq!(state.try_get::<i64>("", "refused_bindings")?, 0);
    assert_eq!(state.try_get::<i64>("", "schema_events")?, 1);
    // Making Size values mandatory on each SKU does not make Size itself
    // mandatory in the configuration. Both existing SKUs already have it.
    schema
        .bind_category_attribute(
            tenant,
            actor,
            binding(SIZE, true, VariantAxisPolicy::Allowed, false),
        )
        .await?;
    Ok(())
}

async fn verify_optional_axis_removal(
    db: &DatabaseConnection,
    catalog: &CatalogService,
    tenant: Uuid,
    actor: Uuid,
    product: &ProductResponse,
) -> TestResult<()> {
    let product_id = product.id;
    attach_variant_images(db, tenant, product_id).await?;
    let links = || axis_preserved_links(db, tenant, product_id);
    let prior = links().await?;
    assert_eq!(prior.as_array().ok_or("missing SKU links")?.len(), 2);
    let mut removal = SetVariantAxesInput {
        axes: vec![VariantAxisInput {
            attribute_id: COLOR,
            position: 0,
            allowed_option_ids: vec![RED, BLUE],
        }],
        expected_state: None,
        reassignments: vec![],
    };
    let preview = catalog
        .preview_variant_axes(tenant, product_id, removal.clone())
        .await?;
    assert!(
        preview.can_apply && preview.has_changes && preview.conflicts.is_empty(),
        "{preview:?}"
    );
    removal.expected_state = Some(preview.state_token);
    let remaining = catalog
        .set_variant_axes(tenant, actor, product_id, removal.clone())
        .await?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].attribute_id, COLOR);
    assert_eq!(
        links().await?,
        prior,
        "axis edit must preserve collaborator links and the ordinary SKU Size value"
    );
    let saved = db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT CAST(status AS TEXT) AS status, revision,
                (SELECT COUNT(*) FROM product_attribute_values WHERE tenant_id = $1 AND product_id = $2
                  AND attribute_id = $3) AS root_color
         FROM products WHERE tenant_id = $1 AND id = $2",
        [tenant.into(), product_id.into(), COLOR.into()],
    )).await?.ok_or("missing Product after optional axis removal")?;
    assert_eq!(saved.try_get::<String>("", "status")?, "active");
    assert_eq!(
        saved.try_get::<i32>("", "revision")?,
        preview.product_revision + 1
    );
    assert_eq!(saved.try_get::<i64>("", "root_color")?, 0);
    let stale = catalog
        .set_variant_axes(tenant, actor, product_id, removal)
        .await;
    assert!(
        matches!(&stale, Err(CommerceError::Validation(message)) if message.contains("stale")),
        "{stale:?}"
    );
    assert_eq!(links().await?, prior);
    Ok(())
}

async fn attach_variant_images(
    db: &DatabaseConnection, tenant: Uuid, product_id: Uuid,
) -> TestResult<()> {
    db.execute_unprepared(&format!(
        r#"
        WITH images AS (
            INSERT INTO product_images (id, product_id, media_id, position)
            SELECT gen_random_uuid(), product_id, gen_random_uuid(), position
            FROM product_variants WHERE tenant_id = '{tenant}' AND product_id = '{product_id}'
            RETURNING id, position
        )
        UPDATE product_variants AS variant SET image_id = images.id FROM images
        WHERE variant.tenant_id = '{tenant}' AND variant.product_id = '{product_id}'
          AND variant.position = images.position;
    "#
    ))
    .await?;
    Ok(())
}

pub(super) async fn axis_preserved_links(
    db: &DatabaseConnection, tenant: Uuid, product_id: Uuid,
) -> Result<Value, Box<dyn Error + Send + Sync>> {
    let row = db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT jsonb_agg(jsonb_build_array(variant.id, variant.sku, price.id, price.amount,
                 item.id, level.id, level.stocked_quantity, image.id, image.media_id, choice.option_id)
                 ORDER BY variant.id) AS links
         FROM product_variants variant
         JOIN prices price ON price.variant_id = variant.id
         JOIN inventory_items item ON item.variant_id = variant.id
         JOIN inventory_levels level ON level.inventory_item_id = item.id
         JOIN product_images image ON image.id = variant.image_id AND image.product_id = variant.product_id
         JOIN product_variant_attribute_values size ON size.tenant_id = variant.tenant_id
             AND size.variant_id = variant.id AND size.attribute_id = $3
         JOIN product_variant_attribute_value_options choice ON choice.tenant_id = variant.tenant_id
             AND choice.value_id = size.id
         WHERE variant.tenant_id = $1 AND variant.product_id = $2",
        [tenant.into(), product_id.into(), SIZE.into()],
    )).await?.ok_or("missing Product collaborator links")?;
    Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<Value>("", "links")?)
}

async fn verify_optional_axis_collision(
    catalog: &CatalogService,
    tenant: Uuid,
    actor: Uuid,
    mut input: CreateProductInput,
) -> TestResult<ProductResponse> {
    input.translations[0].title = "Collision fixture lamp".into();
    input.translations[0].handle = Some("axis-removal-collision".into());
    input.variants[0].sku = Some("collision-red-small".into());
    input.variants[1].sku = Some("collision-red-large".into());
    let color = input.variants[1]
        .axis_values
        .iter_mut()
        .find(|pair| pair.attribute_id == COLOR)
        .ok_or("fixture color missing")?;
    color.option_id = RED;
    let product = catalog.create_product(tenant, actor, input).await?;
    let mut removal = SetVariantAxesInput {
        axes: vec![VariantAxisInput {
            attribute_id: COLOR,
            position: 0,
            allowed_option_ids: vec![RED, BLUE],
        }],
        expected_state: None,
        reassignments: vec![],
    };
    let preview = catalog
        .preview_variant_axes(tenant, product.id, removal.clone())
        .await?;
    assert!(!preview.can_apply);
    let collision = preview
        .conflicts
        .iter()
        .find(|conflict| conflict.kind == VariantAxesConflictKind::DuplicateCombination)
        .ok_or("expected collision when both variants become Red")?;
    let mut expected: Vec<_> = product.variants.iter().map(|variant| variant.id).collect();
    expected.sort_unstable();
    let mut conflicts = collision.variant_ids.clone();
    conflicts.sort_unstable();
    assert_eq!(conflicts, expected);
    removal.expected_state = Some(preview.state_token.clone());
    let refused = catalog
        .set_variant_axes(tenant, actor, product.id, removal.clone())
        .await;
    assert!(
        matches!(&refused, Err(CommerceError::Validation(message)) if message.contains("unresolved combinations")),
        "{refused:?}"
    );
    removal.expected_state = None;
    let after = catalog
        .preview_variant_axes(tenant, product.id, removal)
        .await?;
    assert_eq!(
        serde_json::to_value(&after)?,
        serde_json::to_value(&preview)?
    );
    Ok(product)
}
