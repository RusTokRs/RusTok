//! Twenty ordered assertions against one synthetic Product on one scratch database.
use rust_decimal::Decimal;
use rustok_api::Patch;
use rustok_product::{
    CatalogService, CreateProductInput, CreateVariantInput, PriceInput, ProductStatus,
    ProductTranslationInput, UpdateProductImageInput, UpdateProductInput, UpdateVariantInput,
};

use super::*;
use crate::product_index::storefront_projection::ProductStorefrontIndexCardDifference;

#[tokio::test]
#[ignore = "requires an explicitly configured disposable PostgreSQL test database"]
async fn storefront_twenty_steps_for_one_product() -> TestResult<()> {
    let url = env::var(DATABASE_ENV)?;
    if !url.starts_with("postgresql://") && !url.starts_with("postgres://") {
        return Err("explicit disposable PostgreSQL URL required".into());
    }
    let database = TestDatabase::setup()
        .await?
        .ok_or("missing evidence database")?;
    let result = run(&database).await;
    let cleanup = database.cleanup().await;
    result?;
    cleanup
}

fn translation(locale: &str, title: &str, handle: &str) -> ProductTranslationInput {
    ProductTranslationInput {
        locale: locale.into(),
        title: title.into(),
        handle: Some(handle.into()),
        description: None,
        meta_title: None,
        meta_description: None,
    }
}

fn price(amount: i64) -> PriceInput {
    PriceInput {
        currency_code: "USD".into(),
        channel_id: None,
        channel_slug: None,
        amount: Decimal::from(amount),
        compare_at_amount: None,
    }
}

async fn refresh(
    db: &TestDatabase,
    runtime: &EvidenceRuntime,
    id: Uuid,
    locales: &[&str],
) -> TestResult<()> {
    embedded_relation_resolver(db.owner.clone())
        .reconcile_product(TENANT_ID, id)
        .await?;
    for locale in locales {
        let batch = runtime
            .sources
            .load(IndexSourceLoadRequest::new(vec![product_key(id, locale)?])?)
            .await?;
        assert_eq!(batch.mutations().len(), 1);
        let mutation = batch.into_mutations().remove(0);
        let delivery = MutationDelivery::from_event(PRODUCT_SOURCE, mutation)?;
        let result = runtime
            .mutations
            .apply(runtime.schemas.registry(), &delivery)
            .await?;
        assert!(matches!(
            result,
            MutationApplyOutcome::Applied { .. } | MutationApplyOutcome::Duplicate { .. }
        ));
    }
    Ok(())
}

async fn outbox_count(db: &DatabaseConnection) -> TestResult<i64> {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT COUNT(*) AS total FROM sys_events",
        ))
        .await?
        .ok_or("missing Outbox count")?;
    Ok(row.try_get("", "total")?)
}

fn step(completed: &mut Vec<&'static str>, label: &'static str) {
    completed.push(label);
    #[allow(clippy::print_stdout)]
    {
        println!("M7_LIFECYCLE_STEP={:02} {label}", completed.len());
    }
}

fn both_absent(
    execution: &crate::product_index::storefront_shadow_executor::ProductStorefrontIndexShadowExecution,
    id: Uuid,
) -> TestResult<()> {
    assert!(execution.authoritative.items.iter().all(|row| row.id != id));
    assert!(
        execution
            .projected
            .as_ref()
            .map_err(|e| e.to_string())?
            .items
            .iter()
            .all(|row| row.entity_id != id)
    );
    Ok(())
}

async fn run(db: &TestDatabase) -> TestResult<()> {
    let mut steps = Vec::new();
    let manager = SchemaManager::new(&db.owner);
    for migration in rustok_region::migrations::migrations()
        .into_iter()
        .chain(rustok_pricing::migrations::migrations())
        .chain(rustok_outbox::OutboxModule.migrations())
    {
        migration.up(&manager).await?;
    }
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.owner.clone())));
    let pricing = rustok_pricing::in_process_product_pricing_port(
        Some(rustok_product::in_process_product_variant_pricing_reference_port()),
        events.clone(),
        Some(crate::in_process_pricing_channel_runtime(db.owner.clone())),
    );
    let taxonomy = crate::in_process_product_taxonomy_port(db.owner.clone());
    let catalog = CatalogService::new(db.owner.clone(), events.clone())
        .with_pricing_port(pricing.clone())
        .with_taxonomy_port(taxonomy.clone());
    let product_runtime = ProductCatalogReadRuntime::in_process_with_collaborators(
        db.owner.clone(),
        events,
        Some(pricing),
        None,
        Some(taxonomy),
    );
    let runtime = index_runtime(db).await?;
    materialize_products(&runtime).await?;
    let shadow = ProductStorefrontIndexShadowExecutor::new(product_runtime, runtime.query.clone());
    let page = storefront_query(None, StorefrontProductSortDirection::Asc, 1, 12)?
        .with_currency_code(Some("USD".into()))?;
    let shadow = &shadow;
    let evaluate = |locale: &'static str, query: StorefrontProductListQuery| async move {
        shadow
            .execute(
                PortContext {
                    locale: locale.to_owned(),
                    ..port_context()
                },
                "en".into(),
                Some("online".into()),
                Some(CHANNEL_ID),
                query,
            )
            .await
    };
    let actor = Uuid::from_u128(0x5940);

    // 01: owner command creates both locales, a variant and a native price.
    let created = catalog
        .create_product(
            TENANT_ID,
            actor,
            CreateProductInput {
                translations: vec![
                    translation("en", "Lifecycle 50% A_B", "lifecycle-en"),
                    translation("fi", "Elinkaari 50% A_B", "lifecycle-fi"),
                ],
                variants: vec![CreateVariantInput {
                    sku: Some("m7-lifecycle-sku".into()),
                    barcode: None,
                    shipping_profile_slug: None,
                    axis_values: vec![],
                    attribute_values: vec![],
                    prices: vec![price(19)],
                    inventory_quantity: 0,
                    inventory_policy: "deny".into(),
                    weight: None,
                    weight_unit: None,
                }],
                metadata: serde_json::json!({}),
                ..Default::default()
            },
        )
        .await?;
    let id = created.id;
    let variant = &created.variants[0];
    assert_eq!(created.status, ProductStatus::Draft);
    assert_eq!(created.translations.len(), 2);
    assert_eq!(variant.prices[0].amount, Decimal::from(19));
    step(
        &mut steps,
        "create_draft_with_variant_price_and_two_locales",
    );

    refresh(db, &runtime, id, &["en", "fi"]).await?;
    both_absent(&evaluate("fi", page.clone()).await?, id)?;
    step(&mut steps, "materialized_draft_hidden_in_both_reads");

    let published = catalog.publish_product(TENANT_ID, actor, id).await?;
    assert_eq!(published.status, ProductStatus::Active);
    refresh(db, &runtime, id, &["en", "fi"]).await?;
    let visible = evaluate("fi", page.clone()).await?;
    assert_eq!(visible.card_parity, Some(Ok(())));
    assert_eq!(visible.authoritative.total, 4);
    step(&mut steps, "publish_and_match_page_count");

    let before_repeat = outbox_count(&db.owner).await?;
    let repeated = catalog.publish_product(TENANT_ID, actor, id).await?;
    assert_eq!(repeated.revision, published.revision);
    assert_eq!(repeated.published_at, published.published_at);
    assert_eq!(outbox_count(&db.owner).await?, before_repeat);
    step(
        &mut steps,
        "repeat_publish_without_event_or_revision_change",
    );

    assert_eq!(
        owner_item(&visible.authoritative, id)?.title,
        "Elinkaari 50% A_B"
    );
    assert_eq!(
        projected_string(index_item(public_for_execution(&visible)?, id)?, "handle")?,
        Some("lifecycle-fi"),
    );
    step(&mut steps, "read_requested_finnish_title_and_handle");

    let fallback = evaluate("sv", page.clone()).await?;
    assert_eq!(
        owner_item(&fallback.authoritative, id)?.title,
        "Lifecycle 50% A_B"
    );
    assert_eq!(
        projected_string(index_item(public_for_execution(&fallback)?, id)?, "title")?,
        Some("Lifecycle 50% A_B"),
    );
    step(&mut steps, "read_english_fallback_when_swedish_missing");

    let renamed = catalog
        .update_product(
            TENANT_ID,
            actor,
            id,
            UpdateProductInput {
                translations: Some(vec![translation(
                    "fi",
                    "Uusi elinkaari 50% A_B",
                    "lifecycle-fi-new",
                )]),
                expected_revision: Some(published.revision),
                ..Default::default()
            },
        )
        .await?;
    let stale = evaluate("fi", page.clone()).await?;
    assert_eq!(
        owner_item(&stale.authoritative, id)?.title,
        "Uusi elinkaari 50% A_B"
    );
    assert!(
        stale
            .projected
            .as_ref()
            .map_err(|e| e.to_string())?
            .items
            .iter()
            .all(|row| row.entity_id != id)
    );
    step(
        &mut steps,
        "rename_and_withhold_stale_index_row_before_refresh",
    );

    refresh(db, &runtime, id, &["en"]).await?;
    let partial = evaluate("fi", page.clone()).await?;
    assert!(partial.comparison.is_some_and(|raw| raw.is_match()));
    assert_eq!(
        partial.card_parity,
        Some(Err(ProductStorefrontIndexCardDifference::ProjectedField {
            entity_id: id,
            field: "title",
        }))
    );
    step(
        &mut steps,
        "fallback_delivery_alone_cannot_pass_card_parity",
    );

    refresh(db, &runtime, id, &["fi"]).await?;
    let refreshed = evaluate("fi", page.clone()).await?;
    assert_eq!(refreshed.card_parity, Some(Ok(())));
    assert_eq!(
        projected_string(index_item(public_for_execution(&refreshed)?, id)?, "handle")?,
        Some("lifecycle-fi-new"),
    );
    step(&mut steps, "deliver_requested_locale_and_recover_parity");

    let batch = runtime
        .sources
        .load(IndexSourceLoadRequest::new(vec![product_key(id, "fi")?])?)
        .await?;
    let mutation = batch.into_mutations().remove(0);
    let replay = MutationDelivery::from_event(PRODUCT_SOURCE, mutation)?;
    assert!(matches!(
        runtime
            .mutations
            .apply(runtime.schemas.registry(), &replay)
            .await?,
        MutationApplyOutcome::Duplicate { .. }
    ));
    step(&mut steps, "redeliver_same_source_mutation_idempotently");

    let events_before_conflict = outbox_count(&db.owner).await?;
    assert!(
        catalog
            .update_product(
                TENANT_ID,
                actor,
                id,
                UpdateProductInput {
                    vendor: Patch::Set("Stale edit".into()),
                    expected_revision: Some(published.revision),
                    ..Default::default()
                }
            )
            .await
            .is_err()
    );
    assert_eq!(outbox_count(&db.owner).await?, events_before_conflict);
    assert_eq!(
        evaluate("fi", page.clone()).await?.card_parity,
        Some(Ok(()))
    );
    step(&mut steps, "reject_old_editorial_revision_without_an_event");

    let variant = catalog
        .update_variant(
            TENANT_ID,
            actor,
            variant.id,
            UpdateVariantInput {
                sku: Patch::Set("m7-lifecycle-sku-edited".into()),
                prices: Some(vec![price(23)]),
                expected_revision: Some(variant.revision.clone()),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(variant.sku.as_deref(), Some("m7-lifecycle-sku-edited"));
    let repriced = evaluate("fi", page.clone()).await?;
    assert_eq!(
        owner_item(&repriced.authoritative, id)?
            .price_from
            .as_ref()
            .map(|p| p.amount),
        Some(Decimal::from(23))
    );
    // Variant price and SKU remain owner facts; materialize the current root
    // revision if the Variant update advanced its projection fence.
    refresh(db, &runtime, id, &["en", "fi"]).await?;
    assert_eq!(
        evaluate("fi", page.clone()).await?.card_parity,
        Some(Ok(()))
    );
    step(&mut steps, "change_variant_sku_and_native_price");

    let image_id = Uuid::new_v4();
    let media_id = Uuid::new_v4();
    // Deliberate fixture: the Media upload/hold transport is not under test.
    db.owner.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO product_images (id, product_id, media_id, position) VALUES ($1, $2, $3, 0)",
        [image_id.into(), id.into(), media_id.into()],
    )).await?;
    let image = evaluate("fi", page.clone()).await?;
    assert_eq!(image.card_parity, Some(Ok(())));
    assert_eq!(
        owner_item(&image.authoritative, id)?
            .primary_image
            .as_ref()
            .map(|i| i.media_id),
        Some(media_id)
    );
    step(&mut steps, "read_primary_photo_from_isolated_fixture");

    catalog
        .update_product_image(
            TENANT_ID,
            actor,
            id,
            image_id,
            UpdateProductImageInput {
                position: None,
                alt_text: Some("Kahva".into()),
                locale: Some("fi".into()),
            },
        )
        .await?;
    let alt = evaluate("fi", page.clone()).await?;
    assert_eq!(alt.card_parity, Some(Ok(())));
    assert_eq!(
        owner_item(&alt.authoritative, id)?
            .primary_image
            .as_ref()
            .and_then(|v| v.alt_text.as_deref()),
        Some("Kahva")
    );
    step(&mut steps, "edit_and_read_localized_photo_alt_text");

    // Fetch the latest owner revision before the next optimistic command.
    let read_revision = || async {
        let row = db
            .owner
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT revision FROM products WHERE tenant_id = $1 AND id = $2",
                [TENANT_ID.into(), id.into()],
            ))
            .await?
            .ok_or("missing lifecycle product")?;
        Ok::<_, Box<dyn Error + Send + Sync>>(row.try_get::<i32>("", "revision")?)
    };
    assert!(read_revision().await? >= renamed.revision);
    catalog
        .update_product(
            TENANT_ID,
            actor,
            id,
            UpdateProductInput {
                tags: Some(vec!["M7 lifecycle tag".into()]),
                expected_revision: Some(read_revision().await?),
                ..Default::default()
            },
        )
        .await?;
    refresh(db, &runtime, id, &["en", "fi"]).await?;
    let tagged = evaluate("fi", page.clone()).await?;
    assert_eq!(tagged.card_parity, Some(Ok(())));
    assert_eq!(
        owner_item(&tagged.authoritative, id)?.tags,
        ["M7 lifecycle tag"]
    );
    step(&mut steps, "assign_and_hydrate_taxonomy_tag");

    let search = storefront_query(Some("50% A_B"), StorefrontProductSortDirection::Asc, 1, 12)?;
    let searched = evaluate("fi", search).await?;
    assert_eq!(owner_item(&searched.authoritative, id)?.id, id);
    assert!(searched.projected.is_err());
    assert!(searched.card_parity.is_none());
    step(&mut steps, "literal_title_search_stays_owner_only");

    catalog.update_product(TENANT_ID, actor, id, UpdateProductInput {
        metadata: Some(serde_json::json!({"channel_visibility":{"allowed_channel_slugs":["elsewhere"]}})),
        expected_revision: Some(read_revision().await?),
        ..Default::default()
    }).await?;
    both_absent(&evaluate("fi", page.clone()).await?, id)?;
    step(
        &mut steps,
        "revoke_channel_before_refresh_and_hide_both_sides",
    );

    let restored = catalog
        .update_product(
            TENANT_ID,
            actor,
            id,
            UpdateProductInput {
                metadata: Some(
                    serde_json::json!({"channel_visibility":{"allowed_channel_slugs":[]}}),
                ),
                expected_revision: Some(read_revision().await?),
                ..Default::default()
            },
        )
        .await?;
    assert_eq!(
        restored
            .metadata
            .pointer("/channel_visibility/allowed_channel_slugs"),
        Some(&serde_json::json!([])),
    );
    refresh(db, &runtime, id, &["en", "fi"]).await?;
    let active = evaluate("fi", page.clone()).await?;
    assert_eq!(active.card_parity, Some(Ok(())));
    assert_eq!(owner_item(&active.authoritative, id)?.id, id);
    step(&mut steps, "restore_channel_and_reconcile");

    let draft = catalog.unpublish_product(TENANT_ID, actor, id).await?;
    assert_eq!(draft.status, ProductStatus::Draft);
    refresh(db, &runtime, id, &["en", "fi"]).await?;
    both_absent(&evaluate("fi", page.clone()).await?, id)?;
    step(&mut steps, "unpublish_and_remove_from_page_and_count");

    let archived = catalog.archive_product(TENANT_ID, actor, id).await?;
    assert_eq!(archived.status, ProductStatus::Archived);
    refresh(db, &runtime, id, &["en", "fi"]).await?;
    let final_read = evaluate("fi", page).await?;
    both_absent(&final_read, id)?;
    assert_eq!(final_read.card_parity, Some(Ok(())));
    assert_eq!(final_read.authoritative.total, 3);
    step(&mut steps, "archive_and_verify_final_owner_index_state");
    assert_eq!(steps.len(), 20);
    Ok(())
}
