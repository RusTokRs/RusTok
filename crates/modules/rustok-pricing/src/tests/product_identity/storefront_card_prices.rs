use super::*;
use rustok_pricing_ports::{
    STOREFRONT_CARD_PRICE_READ_CLAIM, StorefrontCardPriceReadPort, StorefrontCardPriceRequest,
};

async fn storefront_channel(db: &DatabaseConnection, tenant_id: Uuid) -> Uuid {
    use rustok_channel::entities::{
        channel, channel_module_binding, channel_oauth_app, channel_target,
    };
    let backend = DatabaseBackend::Sqlite;
    let schema = Schema::new(backend);
    for statement in [
        schema.create_table_from_entity(channel::Entity),
        schema.create_table_from_entity(channel_target::Entity),
        schema.create_table_from_entity(channel_module_binding::Entity),
        schema.create_table_from_entity(channel_oauth_app::Entity),
    ] {
        db.execute_raw(backend.build(&statement)).await.unwrap();
    }
    // Channel's owner port also loads localized names. No name rows are needed here.
    db.execute_unprepared(
        "CREATE TABLE channel_translations (tenant_id TEXT, channel_id TEXT, locale TEXT, name TEXT)"
    ).await.unwrap();
    let id = Uuid::from_u128(111);
    let now = chrono::Utc::now().fixed_offset();
    channel::ActiveModel {
        id: Set(id),
        tenant_id: Set(tenant_id),
        slug: Set("web".to_owned()),
        is_active: Set(true),
        is_default: Set(true),
        settings: Set(json!({})),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(db)
    .await
    .unwrap();
    id
}

fn call_context(tenant_id: Uuid) -> PortContext {
    let mut context = context(tenant_id)
        .with_channel("web")
        .with_claim(STOREFRONT_CARD_PRICE_READ_CLAIM);
    context.actor = PortActor::service("product-test");
    context
}

#[tokio::test]
async fn selected_skus_supply_exact_card_prices_without_product_storage() {
    let db = database(true).await;
    let tenant = Uuid::from_u128(1);
    let product_id = Uuid::from_u128(2);
    let variant_id = Uuid::from_u128(3);
    let channel_id = storefront_channel(&db, tenant).await;
    price(&db, variant_id).await;
    for (code, amount, reference, channel) in [
        ("USD", 1300, Some(2300), Some(channel_id)),
        // A retired identity with the reused slug must never shadow current prices.
        ("USD", 100, None, Some(Uuid::from_u128(112))),
        ("GBP", 100, None, Some(Uuid::from_u128(112))),
        ("EUR", 750, None, None),
    ] {
        crate::entities::price::ActiveModel {
            id: Set(Uuid::new_v4()),
            variant_id: Set(variant_id),
            currency_code: Set(code.to_owned()),
            amount: Set(Decimal::new(amount, 2)),
            compare_at_amount: Set(reference.map(|value| Decimal::new(value, 2))),
            channel_id: Set(channel),
            channel_slug: Set(channel.map(|_| "web".to_owned())),
            price_list_id: Set(None),
            region_id: Set(None),
            min_quantity: Set(None),
            max_quantity: Set(None),
            legacy_amount: Set(None),
            legacy_compare_at_amount: Set(None),
        }
        .insert(&db)
        .await
        .unwrap();
    }
    let owner = Arc::new(SelectedProduct::new(
        tenant,
        product_id,
        &[variant_id],
        IdentityReply::Exact,
    ));
    let service = crate::tests::embedded_pricing_service(db.clone(), events())
        .with_channel_runtime(Some(crate::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .with_product_catalog_read_runtime(owner.runtime(true));
    for (currency_code, expected, compare_at) in [
        ("usd", Some(1300), Some(2300)),
        ("EUR", Some(750), None),
        ("GBP", None, None),
    ] {
        let cards = service
            .read_storefront_card_prices(
                call_context(tenant),
                StorefrontCardPriceRequest {
                    product_ids: vec![product_id],
                    currency_code: Some(currency_code.to_owned()),
                },
            )
            .await
            .unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].product_id, product_id);
        assert_eq!(
            cards[0].price.as_ref().map(|price| price.amount),
            expected.map(|value| Decimal::new(value, 2))
        );
        assert_eq!(
            cards[0]
                .price
                .as_ref()
                .and_then(|price| price.compare_at_amount),
            compare_at.map(|value| Decimal::new(value, 2))
        );
        assert_eq!(
            cards[0].price.as_ref().is_some_and(|price| price.on_sale),
            compare_at.is_some()
        );
    }
    assert_eq!(owner.lists.lock().unwrap().len(), 3);
    assert!(owner.reads.lock().unwrap().is_empty());
    assert!(owner.catalog_reads.lock().unwrap().is_empty());
}

#[tokio::test]
async fn foreign_sku_and_untrusted_callers_never_read_prices() {
    let db = database(false).await;
    let tenant = Uuid::from_u128(1);
    let product_id = Uuid::from_u128(2);
    let variant_id = Uuid::from_u128(3);
    storefront_channel(&db, tenant).await;
    let foreign = ProductVariantIdentitySnapshot {
        tenant_id: Uuid::from_u128(99),
        product_id,
        variant_id,
    };
    let owner = Arc::new(SelectedProduct::new(
        tenant,
        product_id,
        &[variant_id],
        IdentityReply::Fixed(vec![foreign]),
    ));
    let service = crate::tests::embedded_pricing_service(db.clone(), events())
        .with_channel_runtime(Some(crate::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .with_product_catalog_read_runtime(owner.runtime(true));
    let request = StorefrontCardPriceRequest {
        product_ids: vec![product_id],
        currency_code: None,
    };
    let rejected = service
        .read_storefront_card_prices(context(tenant).with_channel("web"), request.clone())
        .await
        .unwrap_err();
    assert_eq!(rejected.kind, PortErrorKind::Forbidden);
    assert!(owner.lists.lock().unwrap().is_empty());
    let rejected = service
        .read_storefront_card_prices(call_context(tenant), request)
        .await
        .unwrap_err();
    assert_eq!(rejected.code, "pricing.variant_identity_invalid");
    assert_eq!(owner.lists.lock().unwrap().len(), 1);
    let rejected = service
        .read_storefront_variant_base_prices(
            context(tenant).with_channel("web"),
            vec![product_id],
            "USD".to_owned(),
        )
        .await
        .unwrap_err();
    assert_eq!(rejected.kind, PortErrorKind::Forbidden);
    assert_eq!(owner.lists.lock().unwrap().len(), 1);
    let rejected = service
        .read_storefront_variant_base_prices(
            call_context(tenant),
            vec![product_id],
            "USD".to_owned(),
        )
        .await
        .unwrap_err();
    assert_eq!(rejected.code, "pricing.variant_identity_invalid");
    assert_eq!(owner.lists.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn variant_base_prices_preserve_channel_currency_and_missing_skus() {
    let db = database(true).await;
    let tenant = Uuid::from_u128(1);
    let product_id = Uuid::from_u128(2);
    let [a, b, no_usd, free] = [3, 4, 5, 6].map(Uuid::from_u128);
    let channel_id = storefront_channel(&db, tenant).await;
    for (variant_id, currency_code, amount, channel_slug, scoped_region) in [
        (a, "USD", 900, None, false),
        (a, "USD", 1300, Some("web"), false),
        (a, "USD", 300, Some("web"), true),
        (b, "USD", 1200, None, false),
        (b, "USD", 100, Some("elsewhere"), false),
        (no_usd, "EUR", 50, None, false),
        (free, "USD", 0, None, false),
    ] {
        crate::entities::price::ActiveModel {
            id: Set(Uuid::new_v4()),
            variant_id: Set(variant_id),
            currency_code: Set(currency_code.to_owned()),
            amount: Set(Decimal::new(amount, 2)),
            compare_at_amount: Set(
                (variant_id == a && amount == 1300).then(|| Decimal::new(2300, 2))
            ),
            channel_id: Set((channel_slug == Some("web")).then_some(channel_id)),
            channel_slug: Set(channel_slug.map(str::to_owned)),
            price_list_id: Set(None),
            region_id: Set(scoped_region.then(|| Uuid::from_u128(17))),
            min_quantity: Set(None),
            max_quantity: Set(None),
            legacy_amount: Set(None),
            legacy_compare_at_amount: Set(None),
        }
        .insert(&db)
        .await
        .unwrap();
    }

    let owner = Arc::new(SelectedProduct::new(
        tenant,
        product_id,
        &[free, b, a, no_usd],
        IdentityReply::Exact,
    ));
    let service = crate::tests::embedded_pricing_service(db.clone(), events())
        .with_channel_runtime(Some(crate::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .with_product_catalog_read_runtime(owner.runtime(true));
    let actual = service
        .read_storefront_variant_base_prices(
            call_context(tenant),
            vec![product_id],
            "usd".to_owned(),
        )
        .await
        .unwrap();
    assert_eq!(
        actual
            .iter()
            .map(|item| (
                item.product_id,
                item.variant_id,
                item.price.as_ref().map(|price| price.amount)
            ))
            .collect::<Vec<_>>(),
        [
            (product_id, a, Some(Decimal::new(1300, 2))),
            (product_id, b, Some(Decimal::new(1200, 2))),
            (product_id, no_usd, None),
            (product_id, free, Some(Decimal::ZERO)),
        ]
    );
    assert!(
        actual
            .iter()
            .filter_map(|item| item.price.as_ref())
            .all(|price| price.currency_code == "USD")
    );
    let matched = actual[0].price.as_ref().unwrap();
    assert_eq!(matched.compare_at_amount, Some(Decimal::new(2300, 2)));
    assert!(matched.on_sale);
    assert_eq!(owner.lists.lock().unwrap().len(), 1);

    let rejected = service
        .read_storefront_variant_base_prices(call_context(tenant), vec![product_id], String::new())
        .await
        .unwrap_err();
    assert_eq!(rejected.code, "pricing.storefront_card_currency_invalid");
    assert_eq!(owner.lists.lock().unwrap().len(), 1);
}
