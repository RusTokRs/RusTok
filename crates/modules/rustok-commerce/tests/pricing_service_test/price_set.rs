use super::*;

#[tokio::test]
async fn base_price_write_invalidates_catalog_variant_predecessor() {
    use rustok_product::dto::UpdateVariantInput;
    use rustok_product::entities::product_variant;

    let (db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_, variant_id) = create_test_product(&catalog, tenant_id).await;
    let previous = product_variant::Entity::find_by_id(variant_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .index_revision;
    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(49.99), None)
        .await
        .unwrap();
    let current = product_variant::Entity::find_by_id(variant_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .index_revision;
    assert!(current > previous);
    let error = catalog
        .update_variant(
            tenant_id,
            actor_id,
            variant_id,
            UpdateVariantInput {
                expected_revision: Some(previous.to_string()),
                sku: rustok_api::Patch::Set("STALE-SKU".into()),
                ..Default::default()
            },
        )
        .await
        .expect_err("stale catalog predecessor");
    assert_eq!(
        rustok_product::map_product_public_error(&error, "test", "test").code,
        "PRODUCT_REVISION_CONFLICT",
    );
    assert_eq!(
        service
            .get_price(tenant_id, variant_id, "USD")
            .await
            .unwrap(),
        Some(dec!(49.99))
    );
}

#[tokio::test]
async fn admin_upsert_returns_saved_base_price_not_a_regional_row() {
    let (db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_, variant_id) = create_test_product(&catalog, tenant_id).await;
    let region_id = seed_pricing_region(&db, tenant_id, "USD").await;
    let regional_id = Uuid::new_v4();

    entities::price::ActiveModel {
        id: Set(regional_id),
        variant_id: Set(variant_id),
        price_list_id: Set(None),
        channel_id: Set(None),
        channel_slug: Set(None),
        currency_code: Set("USD".to_owned()),
        region_id: Set(Some(region_id)),
        amount: Set(dec!(45.00)),
        compare_at_amount: Set(None),
        legacy_amount: Set(Some(4500)),
        legacy_compare_at_amount: Set(None),
        min_quantity: Set(None),
        max_quantity: Set(None),
    }
    .insert(&db)
    .await
    .unwrap();

    for amount in [dec!(79.99), dec!(89.99)] {
        let saved = service
            .upsert_admin_variant_price_with_channel(
                tenant_id,
                actor_id,
                variant_id,
                None,
                "USD",
                amount,
                Some(dec!(99.99)),
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(saved.amount, amount);
        assert_eq!(saved.compare_at_amount, Some(dec!(99.99)));
        assert!(saved.on_sale);
    }

    let regional = entities::price::Entity::find_by_id(regional_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(regional.region_id, Some(region_id));
    assert_eq!(regional.amount, dec!(45.00));
}

#[tokio::test]
async fn test_set_price_success() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(99.99), None)
        .await;

    assert!(result.is_ok());
}

#[tokio::test]
async fn test_set_price_with_compare_at() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service
        .set_price(
            tenant_id,
            actor_id,
            variant_id,
            "USD",
            dec!(79.99),
            Some(dec!(99.99)),
        )
        .await;

    assert!(result.is_ok());
}

#[tokio::test]
async fn test_set_price_persists_decimal_and_legacy_cents() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_price(
            tenant_id,
            actor_id,
            variant_id,
            "KWD",
            dec!(79.994),
            Some(dec!(99.996)),
        )
        .await
        .unwrap();

    let price = entities::price::Entity::find()
        .filter(entities::price::Column::VariantId.eq(variant_id))
        .filter(entities::price::Column::CurrencyCode.eq("KWD"))
        .filter(entities::price::Column::PriceListId.is_null())
        .filter(entities::price::Column::ChannelId.is_null())
        .filter(entities::price::Column::MinQuantity.is_null())
        .filter(entities::price::Column::MaxQuantity.is_null())
        .one(&_db)
        .await
        .unwrap()
        .expect("base row should exist");

    assert_eq!(price.amount, dec!(79.994));
    assert_eq!(price.compare_at_amount, Some(dec!(99.996)));
    assert_eq!(price.legacy_amount, Some(7999));
    assert_eq!(price.legacy_compare_at_amount, Some(10000));
}

#[tokio::test]
async fn test_set_price_clears_compare_at_and_legacy_compare_at_on_existing_row() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_price(
            tenant_id,
            actor_id,
            variant_id,
            "USD",
            dec!(79.99),
            Some(dec!(99.99)),
        )
        .await
        .unwrap();

    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(89.99), None)
        .await
        .unwrap();

    let price = entities::price::Entity::find()
        .filter(entities::price::Column::VariantId.eq(variant_id))
        .filter(entities::price::Column::CurrencyCode.eq("USD"))
        .filter(entities::price::Column::PriceListId.is_null())
        .filter(entities::price::Column::ChannelId.is_null())
        .filter(entities::price::Column::MinQuantity.is_null())
        .filter(entities::price::Column::MaxQuantity.is_null())
        .one(&_db)
        .await
        .unwrap()
        .expect("base row should exist");

    assert_eq!(price.amount, dec!(89.99));
    assert_eq!(price.compare_at_amount, None);
    assert_eq!(price.legacy_amount, Some(8999));
    assert_eq!(price.legacy_compare_at_amount, None);
}

#[tokio::test]
async fn test_set_price_event_uses_currency_minor_units() {
    let (_db, service, catalog, transport) = setup_with_transport().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_price(tenant_id, actor_id, variant_id, "KWD", dec!(99.999), None)
        .await
        .unwrap();
    transport.clear();

    service
        .set_price(
            tenant_id,
            actor_id,
            variant_id,
            "KWD",
            dec!(79.994),
            Some(dec!(99.996)),
        )
        .await
        .unwrap();

    assert_eq!(transport.event_count(), 1);
    let events = transport.events_of_type("PriceUpdated");
    assert_eq!(events.len(), 1);

    match &events[0] {
        DomainEvent::PriceUpdated {
            variant_id: event_variant_id,
            product_id: event_product_id,
            currency,
            old_amount,
            new_amount,
        } => {
            assert_eq!(*event_variant_id, variant_id);
            assert_eq!(*event_product_id, product_id);
            assert_eq!(currency, "KWD");
            assert_eq!(*old_amount, Some(99999));
            assert_eq!(*new_amount, 79994);
        }
        other => panic!("Expected PriceUpdated event, got {other:?}"),
    }
}

#[tokio::test]
async fn test_set_price_tier_persists_quantity_window_and_resolves() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(100.00), None)
        .await
        .unwrap();

    service
        .set_price_tier(
            tenant_id,
            actor_id,
            variant_id,
            "USD",
            dec!(85.00),
            Some(dec!(100.00)),
            Some(10),
            None,
        )
        .await
        .unwrap();

    let prices = service
        .get_variant_prices(tenant_id, variant_id)
        .await
        .unwrap();
    let tier = prices
        .into_iter()
        .find(|price| price.min_quantity == Some(10) && price.max_quantity.is_none())
        .expect("tier row should exist");
    assert_eq!(tier.amount, dec!(85.00));
    assert_eq!(tier.compare_at_amount, Some(dec!(100.00)));

    let resolved = service
        .resolve_variant_price(
            pricing_read_context(tenant_id),
            variant_id,
            rustok_pricing::PriceResolutionContext {
                currency_code: "USD".to_string(),
                region_id: None,
                price_list_id: None,
                channel_id: None,
                channel_slug: None,
                quantity: Some(12),
            },
        )
        .await
        .unwrap()
        .expect("tiered price should resolve");

    assert_eq!(resolved.amount, dec!(85.00));
    assert_eq!(resolved.min_quantity, Some(10));
    assert_eq!(resolved.max_quantity, None);
}

#[tokio::test]
async fn test_set_price_tier_rejects_invalid_quantity_window() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service
        .set_price_tier(
            tenant_id,
            actor_id,
            variant_id,
            "USD",
            dec!(85.00),
            None,
            Some(10),
            Some(5),
        )
        .await;

    assert!(result.is_err());
    match result.unwrap_err() {
        CommerceError::InvalidPrice(message) => {
            assert!(message.contains("Maximum quantity"));
        }
        other => panic!("Expected InvalidPrice error, got {other:?}"),
    }
}

#[tokio::test]
async fn test_set_price_multiple_currencies() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(99.99), None)
        .await
        .unwrap();
    service
        .set_price(tenant_id, actor_id, variant_id, "EUR", dec!(89.99), None)
        .await
        .unwrap();
    service
        .set_price(tenant_id, actor_id, variant_id, "GBP", dec!(79.99), None)
        .await
        .unwrap();

    let usd_price = service
        .get_price(tenant_id, variant_id, "USD")
        .await
        .unwrap();
    let eur_price = service
        .get_price(tenant_id, variant_id, "EUR")
        .await
        .unwrap();
    let gbp_price = service
        .get_price(tenant_id, variant_id, "GBP")
        .await
        .unwrap();

    assert_eq!(usd_price, Some(dec!(99.99)));
    assert_eq!(eur_price, Some(dec!(89.99)));
    assert_eq!(gbp_price, Some(dec!(79.99)));
}

#[tokio::test]
async fn test_set_price_negative_amount() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(-10.00), None)
        .await;

    assert!(result.is_err());
    match result.unwrap_err() {
        CommerceError::InvalidPrice(msg) => {
            assert!(msg.contains("negative"));
        }
        _ => panic!("Expected InvalidPrice error"),
    }
}

#[tokio::test]
async fn test_set_price_invalid_compare_at() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service
        .set_price(
            tenant_id,
            actor_id,
            variant_id,
            "USD",
            dec!(99.99),
            Some(dec!(79.99)),
        )
        .await;

    assert!(result.is_err());
    match result.unwrap_err() {
        CommerceError::InvalidPrice(msg) => {
            assert!(msg.contains("greater"));
        }
        _ => panic!("Expected InvalidPrice error"),
    }
}

#[tokio::test]
async fn test_set_price_zero_amount() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(0.00), None)
        .await;

    assert!(result.is_ok());
}

#[tokio::test]
async fn test_set_price_update_existing() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(99.99), None)
        .await
        .unwrap();

    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(79.99), None)
        .await
        .unwrap();

    let price = service
        .get_price(tenant_id, variant_id, "USD")
        .await
        .unwrap();
    assert_eq!(price, Some(dec!(79.99)));
}

#[tokio::test]
async fn test_set_price_nonexistent_variant() {
    let (_db, service, _catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let fake_variant_id = Uuid::new_v4();

    let result = service
        .set_price(
            tenant_id,
            actor_id,
            fake_variant_id,
            "USD",
            dec!(99.99),
            None,
        )
        .await;

    assert!(result.is_err());
    match result.unwrap_err() {
        CommerceError::VariantNotFound(_) => {}
        _ => panic!("Expected VariantNotFound error"),
    }
}

#[tokio::test]
async fn test_set_prices_bulk() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let prices = vec![
        rustok_commerce_foundation::dto::PriceInput {
            currency_code: "USD".to_string(),
            channel_id: None,
            channel_slug: None,
            amount: dec!(99.99),
            compare_at_amount: None,
        },
        rustok_commerce_foundation::dto::PriceInput {
            currency_code: "EUR".to_string(),
            channel_id: None,
            channel_slug: None,
            amount: dec!(89.99),
            compare_at_amount: None,
        },
        rustok_commerce_foundation::dto::PriceInput {
            currency_code: "GBP".to_string(),
            channel_id: None,
            channel_slug: None,
            amount: dec!(79.99),
            compare_at_amount: None,
        },
    ];

    let result = service
        .set_prices(tenant_id, actor_id, variant_id, prices)
        .await;

    assert!(result.is_ok());

    let usd_price = service
        .get_price(tenant_id, variant_id, "USD")
        .await
        .unwrap();
    let eur_price = service
        .get_price(tenant_id, variant_id, "EUR")
        .await
        .unwrap();
    let gbp_price = service
        .get_price(tenant_id, variant_id, "GBP")
        .await
        .unwrap();

    assert_eq!(usd_price, Some(dec!(99.99)));
    assert_eq!(eur_price, Some(dec!(89.99)));
    assert_eq!(gbp_price, Some(dec!(79.99)));
}

#[tokio::test]
async fn test_set_prices_persists_decimal_and_legacy_cents_for_new_scoped_row() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;
    let channel_id = Uuid::new_v4();
    seed_pricing_channel(&_db, tenant_id, channel_id, "web-store").await;

    service
        .set_prices(
            tenant_id,
            actor_id,
            variant_id,
            vec![rustok_commerce_foundation::dto::PriceInput {
                currency_code: "KWD".to_string(),
                channel_id: Some(channel_id),
                channel_slug: Some("WEB-STORE".to_string()),
                amount: dec!(79.994),
                compare_at_amount: Some(dec!(99.996)),
            }],
        )
        .await
        .unwrap();

    let price = entities::price::Entity::find()
        .filter(entities::price::Column::VariantId.eq(variant_id))
        .filter(entities::price::Column::CurrencyCode.eq("KWD"))
        .filter(entities::price::Column::ChannelId.eq(channel_id))
        .filter(entities::price::Column::PriceListId.is_null())
        .filter(entities::price::Column::MinQuantity.is_null())
        .filter(entities::price::Column::MaxQuantity.is_null())
        .one(&_db)
        .await
        .unwrap()
        .expect("scoped bulk row should exist");

    assert_eq!(price.amount, dec!(79.994));
    assert_eq!(price.compare_at_amount, Some(dec!(99.996)));
    assert_eq!(price.channel_slug.as_deref(), Some("web-store"));
    assert_eq!(price.legacy_amount, Some(7999));
    assert_eq!(price.legacy_compare_at_amount, Some(10000));
}

#[tokio::test]
async fn test_set_prices_rejects_inexact_compare_at_and_rolls_back_batch() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_, variant_id) = create_test_product(&catalog, tenant_id).await;
    let before = service
        .get_price(tenant_id, variant_id, "USD")
        .await
        .unwrap();

    let result = service
        .set_prices(
            tenant_id,
            actor_id,
            variant_id,
            vec![
                rustok_commerce_foundation::dto::PriceInput {
                    currency_code: "USD".into(),
                    channel_id: None,
                    channel_slug: None,
                    amount: dec!(50.00),
                    compare_at_amount: None,
                },
                rustok_commerce_foundation::dto::PriceInput {
                    currency_code: "EUR".into(),
                    channel_id: None,
                    channel_slug: None,
                    amount: dec!(10.00),
                    compare_at_amount: Some(dec!(12.001)),
                },
            ],
        )
        .await;
    assert!(matches!(result, Err(CommerceError::InvalidPrice(_))));
    assert_eq!(
        service
            .get_price(tenant_id, variant_id, "USD")
            .await
            .unwrap(),
        before
    );
    assert_eq!(
        service
            .get_price(tenant_id, variant_id, "EUR")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn test_set_prices_rolls_back_existing_row_updates_when_any_price_is_invalid() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_prices(
            tenant_id,
            actor_id,
            variant_id,
            vec![
                rustok_commerce_foundation::dto::PriceInput {
                    currency_code: "USD".to_string(),
                    channel_id: None,
                    channel_slug: None,
                    amount: dec!(79.99),
                    compare_at_amount: Some(dec!(99.99)),
                },
                rustok_commerce_foundation::dto::PriceInput {
                    currency_code: "EUR".to_string(),
                    channel_id: None,
                    channel_slug: None,
                    amount: dec!(89.99),
                    compare_at_amount: None,
                },
            ],
        )
        .await
        .unwrap();

    let count_before = entities::price::Entity::find()
        .filter(entities::price::Column::VariantId.eq(variant_id))
        .count(&_db)
        .await
        .unwrap();

    let error = service
        .set_prices(
            tenant_id,
            actor_id,
            variant_id,
            vec![
                rustok_commerce_foundation::dto::PriceInput {
                    currency_code: "USD".to_string(),
                    channel_id: None,
                    channel_slug: None,
                    amount: dec!(59.99),
                    compare_at_amount: Some(dec!(79.99)),
                },
                rustok_commerce_foundation::dto::PriceInput {
                    currency_code: "GBP".to_string(),
                    channel_id: None,
                    channel_slug: None,
                    amount: dec!(70.00),
                    compare_at_amount: Some(dec!(60.00)),
                },
            ],
        )
        .await
        .expect_err("invalid bulk input should roll back the transaction");

    match error {
        CommerceError::InvalidPrice(message) => {
            assert!(message.contains("Compare at price must be greater than amount"));
        }
        other => panic!("Expected InvalidPrice error, got {other:?}"),
    }

    let count_after = entities::price::Entity::find()
        .filter(entities::price::Column::VariantId.eq(variant_id))
        .count(&_db)
        .await
        .unwrap();
    assert_eq!(count_after, count_before);

    let usd_price = entities::price::Entity::find()
        .filter(entities::price::Column::VariantId.eq(variant_id))
        .filter(entities::price::Column::CurrencyCode.eq("USD"))
        .filter(entities::price::Column::PriceListId.is_null())
        .filter(entities::price::Column::ChannelId.is_null())
        .filter(entities::price::Column::MinQuantity.is_null())
        .filter(entities::price::Column::MaxQuantity.is_null())
        .one(&_db)
        .await
        .unwrap()
        .expect("usd row should still exist");

    assert_eq!(usd_price.amount, dec!(79.99));
    assert_eq!(usd_price.compare_at_amount, Some(dec!(99.99)));
    assert_eq!(usd_price.legacy_amount, Some(7999));
    assert_eq!(usd_price.legacy_compare_at_amount, Some(9999));

    let gbp_price = entities::price::Entity::find()
        .filter(entities::price::Column::VariantId.eq(variant_id))
        .filter(entities::price::Column::CurrencyCode.eq("GBP"))
        .one(&_db)
        .await
        .unwrap();
    assert!(gbp_price.is_none());
}

#[tokio::test]
async fn test_set_prices_empty_list() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service
        .set_prices(tenant_id, actor_id, variant_id, vec![])
        .await;

    assert!(result.is_ok());
}

#[tokio::test]
async fn test_set_prices_publishes_price_updated_events_with_old_and_new_cents() {
    let (_db, service, catalog, transport) = setup_with_transport().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    transport.clear();

    service
        .set_prices(
            tenant_id,
            actor_id,
            variant_id,
            vec![
                rustok_commerce_foundation::dto::PriceInput {
                    currency_code: "USD".to_string(),
                    channel_id: None,
                    channel_slug: None,
                    amount: dec!(89.99),
                    compare_at_amount: Some(dec!(99.99)),
                },
                rustok_commerce_foundation::dto::PriceInput {
                    currency_code: "EUR".to_string(),
                    channel_id: None,
                    channel_slug: None,
                    amount: dec!(79.99),
                    compare_at_amount: Some(dec!(99.99)),
                },
            ],
        )
        .await
        .unwrap();

    let events = transport.events_of_type("PriceUpdated");
    assert_eq!(events.len(), 2);

    match &events[0] {
        DomainEvent::PriceUpdated {
            variant_id: event_variant_id,
            product_id: event_product_id,
            currency,
            old_amount,
            new_amount,
        } => {
            assert_eq!(*event_variant_id, variant_id);
            assert_eq!(*event_product_id, product_id);
            assert_eq!(currency, "USD");
            assert_eq!(*old_amount, Some(9999));
            assert_eq!(*new_amount, 8999);
        }
        other => panic!("Expected first PriceUpdated event, got {other:?}"),
    }

    match &events[1] {
        DomainEvent::PriceUpdated {
            variant_id: event_variant_id,
            product_id: event_product_id,
            currency,
            old_amount,
            new_amount,
        } => {
            assert_eq!(*event_variant_id, variant_id);
            assert_eq!(*event_product_id, product_id);
            assert_eq!(currency, "EUR");
            assert_eq!(*old_amount, None);
            assert_eq!(*new_amount, 7999);
        }
        other => panic!("Expected second PriceUpdated event, got {other:?}"),
    }
}

#[tokio::test]
async fn test_get_price_existing() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(99.99), None)
        .await
        .unwrap();

    let result = service.get_price(tenant_id, variant_id, "USD").await;

    assert!(result.is_ok());
    let price = result.unwrap();
    assert_eq!(price, Some(dec!(99.99)));
}

#[tokio::test]
async fn test_get_price_nonexistent() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    let result = service.get_price(tenant_id, variant_id, "EUR").await;

    assert!(result.is_ok());
    let price = result.unwrap();
    assert_eq!(price, None);
}

#[tokio::test]
async fn test_get_price_after_update() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(99.99), None)
        .await
        .unwrap();

    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(79.99), None)
        .await
        .unwrap();

    let price = service
        .get_price(tenant_id, variant_id, "USD")
        .await
        .unwrap();
    assert_eq!(price, Some(dec!(79.99)));
}

#[tokio::test]
async fn test_get_variant_prices_multiple() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(99.99), None)
        .await
        .unwrap();
    service
        .set_price(tenant_id, actor_id, variant_id, "EUR", dec!(89.99), None)
        .await
        .unwrap();
    service
        .set_price(tenant_id, actor_id, variant_id, "GBP", dec!(79.99), None)
        .await
        .unwrap();

    let result = service.get_variant_prices(tenant_id, variant_id).await;

    assert!(result.is_ok());
    let prices = result.unwrap();
    assert_eq!(prices.len(), 3);

    let currency_codes: Vec<String> = prices.iter().map(|p| p.currency_code.clone()).collect();
    assert!(currency_codes.contains(&"USD".to_string()));
    assert!(currency_codes.contains(&"EUR".to_string()));
    assert!(currency_codes.contains(&"GBP".to_string()));
}

#[tokio::test]
async fn test_get_variant_prices_empty() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let input = CreateProductInput {
        attribute_values: Default::default(),
        translations: vec![ProductTranslationInput {
            locale: "en".to_string(),
            title: "No Price Product".to_string(),
            description: Some("Variant without prices".to_string()),
            handle: Some(unique_slug("no-price-product")),
            meta_title: None,
            meta_description: None,
        }],
        variant_axes: vec![],
        variants: vec![CreateVariantInput {
            sku: Some(format!(
                "SKU-{}",
                Uuid::new_v4().to_string().split('-').next().unwrap()
            )),
            barcode: None,
            shipping_profile_slug: None,
            axis_values: vec![],
            attribute_values: vec![],
            prices: vec![],
            inventory_quantity: 0,
            inventory_policy: "deny".to_string(),
            weight: Some(dec!(1.5)),
            weight_unit: Some("kg".to_string()),
        }],
        seller_id: None,
        vendor: Some("Test Vendor".to_string()),
        product_type: Some("Physical".to_string()),
        shipping_profile_slug: None,
        primary_category_id: None,
        brands: vec![],
        tags: vec![],
        publish: false,
        metadata: serde_json::json!({}),
    };

    let product = catalog
        .create_product(tenant_id, actor_id, input)
        .await
        .unwrap();
    let variant_id = product.variants[0].id;

    let result = service.get_variant_prices(tenant_id, variant_id).await;

    assert!(result.is_ok());
    let prices = result.unwrap();
    assert_eq!(prices.len(), 0);
}

#[tokio::test]
async fn test_price_reads_are_tenant_scoped() {
    let (_db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_product_id, variant_id) = create_test_product(&catalog, tenant_id).await;

    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(42.00), None)
        .await
        .unwrap();

    // `price` rows carry no tenant column; the variant owns the scope, so a
    // foreign tenant naming the identifier is refused rather than answered.
    let foreign_tenant_id = Uuid::new_v4();
    let foreign_price = service
        .get_price(foreign_tenant_id, variant_id, "USD")
        .await;
    assert!(
        matches!(foreign_price, Err(CommerceError::VariantNotFound(id)) if id == variant_id),
        "a foreign tenant must not read this variant's price row: {foreign_price:?}"
    );
    let foreign_prices = service
        .get_variant_prices(foreign_tenant_id, variant_id)
        .await;
    assert!(
        matches!(foreign_prices, Err(CommerceError::VariantNotFound(id)) if id == variant_id),
        "a foreign tenant must not list this variant's price rows"
    );

    // The owning tenant keeps its reads.
    let owned_price = service
        .get_price(tenant_id, variant_id, "USD")
        .await
        .unwrap();
    assert_eq!(owned_price, Some(dec!(42.00)));
}

#[tokio::test]
async fn test_base_price_authoring_and_discount_preview_share_channel_identity() {
    let (db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_, variant_id) = create_test_product(&catalog, tenant_id).await;
    let channel_id = Uuid::new_v4();
    seed_pricing_channel(&db, tenant_id, channel_id, "web-store").await;
    service
        .set_price_tier_with_channel(
            tenant_id,
            actor_id,
            variant_id,
            "USD",
            dec!(80),
            None,
            None,
            Some("web-store".into()),
            None,
            None,
        )
        .await
        .unwrap();
    let original = service
        .get_variant_prices(tenant_id, variant_id)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.channel_slug.as_deref() == Some("web-store"))
        .unwrap();

    assert_eq!(original.channel_id, Some(channel_id));
    assert_eq!(original.channel_slug.as_deref(), Some("web-store"));

    service
        .set_price_tier_with_channel(
            tenant_id,
            actor_id,
            variant_id,
            "USD",
            dec!(90),
            None,
            Some(channel_id),
            None,
            None,
            None,
        )
        .await
        .unwrap();
    service
        .set_prices(
            tenant_id,
            actor_id,
            variant_id,
            vec![rustok_commerce_foundation::dto::PriceInput {
                currency_code: "USD".into(),
                channel_id: Some(channel_id),
                channel_slug: Some("WEB-STORE".into()),
                amount: dec!(100),
                compare_at_amount: None,
            }],
        )
        .await
        .unwrap();
    let preview = service
        .preview_percentage_discount_with_channel(
            tenant_id,
            variant_id,
            "USD",
            dec!(10),
            Some(channel_id),
            None,
        )
        .await
        .unwrap();
    assert_eq!(preview.current_amount, dec!(100));
    assert_eq!(preview.adjusted_amount, dec!(90));
    let saved = service
        .apply_percentage_discount_with_channel(
            tenant_id,
            actor_id,
            variant_id,
            "USD",
            dec!(10),
            Some(channel_id),
            None,
        )
        .await
        .unwrap();
    assert_eq!(saved.adjusted_amount, preview.adjusted_amount);

    let rows: Vec<_> = service
        .get_variant_prices(tenant_id, variant_id)
        .await
        .unwrap()
        .into_iter()
        .filter(|row| {
            row.channel_id == Some(channel_id) || row.channel_slug.as_deref() == Some("web-store")
        })
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, original.id);
    assert_eq!(rows[0].amount, dec!(90));
    assert_eq!(rows[0].channel_slug, original.channel_slug);
    assert_eq!(rows[0].channel_id, original.channel_id);
}

#[tokio::test]
async fn invalid_stored_price_predecessor_refuses_single_and_batch_events() {
    use rustok_product::entities::product_variant;
    let (db, service, catalog, transport) = setup_with_transport().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let (_, variant_id) = create_test_product(&catalog, tenant_id).await;
    service
        .set_price(tenant_id, actor_id, variant_id, "USD", dec!(10), None)
        .await
        .unwrap();

    let row = entities::price::Entity::find()
        .filter(entities::price::Column::VariantId.eq(variant_id))
        .filter(entities::price::Column::CurrencyCode.eq("USD"))
        .filter(entities::price::Column::ChannelId.is_null())
        .filter(entities::price::Column::ChannelSlug.is_null())
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let id = row.id;
    // Historical money that fits the decimal column but not USD minor units.
    let mut corrupt: entities::price::ActiveModel = row.into();
    corrupt.amount = Set(dec!(10.001));
    corrupt.update(&db).await.unwrap();
    let revision = product_variant::Entity::find_by_id(variant_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .index_revision;
    transport.clear();

    assert!(
        service
            .set_price(tenant_id, actor_id, variant_id, "USD", dec!(12), None)
            .await
            .is_err()
    );
    assert!(
        service
            .set_prices(
                tenant_id,
                actor_id,
                variant_id,
                vec![
                    rustok_commerce_foundation::dto::PriceInput {
                        currency_code: "EUR".into(),
                        channel_id: None,
                        channel_slug: None,
                        amount: dec!(20),
                        compare_at_amount: None,
                    },
                    rustok_commerce_foundation::dto::PriceInput {
                        currency_code: "USD".into(),
                        channel_id: None,
                        channel_slug: None,
                        amount: dec!(12),
                        compare_at_amount: None,
                    },
                ]
            )
            .await
            .is_err()
    );

    assert_eq!(
        entities::price::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .amount,
        dec!(10.001)
    );
    assert_eq!(
        service
            .get_price(tenant_id, variant_id, "EUR")
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        product_variant::Entity::find_by_id(variant_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .index_revision,
        revision
    );
    assert!(transport.events_of_type("PriceUpdated").is_empty());
}

#[tokio::test]
async fn batch_base_price_inserts_persist_both_channel_aliases() {
    let (db, service, catalog) = setup().await;
    let tenant_id = Uuid::new_v4();
    let (_, variant_id) = create_test_product(&catalog, tenant_id).await;
    let channel_id = Uuid::new_v4();
    seed_pricing_channel(&db, tenant_id, channel_id, "web-store").await;
    service
        .set_prices(
            tenant_id,
            Uuid::new_v4(),
            variant_id,
            vec![
                rustok_commerce_foundation::dto::PriceInput {
                    currency_code: "USD".into(),
                    channel_id: None,
                    channel_slug: Some(" WEB-STORE ".into()),
                    amount: dec!(11),
                    compare_at_amount: None,
                },
                rustok_commerce_foundation::dto::PriceInput {
                    currency_code: "EUR".into(),
                    channel_id: Some(channel_id),
                    channel_slug: None,
                    amount: dec!(12),
                    compare_at_amount: None,
                },
            ],
        )
        .await
        .unwrap();
    let rows = service
        .get_variant_prices(tenant_id, variant_id)
        .await
        .unwrap();
    for (currency, amount) in [("USD", dec!(11)), ("EUR", dec!(12))] {
        let row = rows
            .iter()
            .find(|row| row.currency_code == currency && row.channel_id == Some(channel_id))
            .unwrap();
        assert_eq!(row.channel_slug.as_deref(), Some("web-store"));
        assert_eq!(row.amount, amount);
    }
}

// The selected native participant observes the real durable event in the caller
// transaction, then delegates to the real Product revision writer. Injecting a
// refusal *after* the owner write proves rollback of both owners and the outbox.
struct ObservedCatalogPriceRevision {
    changes: std::sync::Mutex<Vec<rustok_product_ports::ProductCatalogPriceRevision>>,
    reject_after_record: bool,
}

#[async_trait::async_trait]
impl rustok_product_ports::ProductCatalogPriceRevisionPort for ObservedCatalogPriceRevision {
    type Transaction = sea_orm::DatabaseTransaction;
    type DatabaseError = sea_orm::DbErr;
    type CoreError = rustok_core::error::Error;

    async fn record_base_price_change_in_tx(
        &self,
        txn: &Self::Transaction,
        change: rustok_product_ports::ProductCatalogPriceRevision,
    ) -> Result<(), rustok_product_ports::ProductPricingFailure<Self::DatabaseError, Self::CoreError>>
    {
        let row = rustok_outbox::entity::Entity::find_by_id(change.price_event_id)
            .one(txn)
            .await?
            .expect("selected Product participant reads Pricing's uncommitted outbox");
        let envelope: rustok_events::EventEnvelope = serde_json::from_value(row.payload).unwrap();
        assert_eq!(row.tenant_id, Some(change.tenant_id));
        assert_eq!(envelope.id, change.price_event_id);
        assert_eq!(envelope.actor_id, Some(change.actor_id));
        assert!(matches!(
            envelope.event,
            DomainEvent::PriceUpdated { product_id, variant_id, .. }
                if product_id == change.product_id && variant_id == change.variant_id
        ));
        rustok_product::in_process_product_catalog_price_revision_port()
            .record_base_price_change_in_tx(txn, change)
            .await?;
        self.changes.lock().unwrap().push(change);
        if self.reject_after_record {
            return Err(rustok_product_ports::ProductPricingFailure::Core(
                rustok_core::error::Error::Internal("injected Product revision refusal".into()),
            ));
        }
        Ok(())
    }
}

async fn catalog_price_revision_fixture(
    reject_after_record: bool,
) -> (
    DatabaseConnection,
    PricingService,
    Uuid,
    Uuid,
    Uuid,
    Arc<ObservedCatalogPriceRevision>,
) {
    let db = setup_test_db().await;
    support::ensure_commerce_schema_with_outbox(&db).await;
    let events = support::outbox_event_bus(&db);
    let (_, catalog) = pricing_fixture(&db, events.clone());
    let tenant = Uuid::new_v4();
    let (product, sku) = create_test_product(&catalog, tenant).await;
    let revision = Arc::new(ObservedCatalogPriceRevision {
        changes: Default::default(),
        reject_after_record,
    });
    let runtime = rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events.clone())
        .with_catalog_price_revision_port(revision.clone());
    let pricing =
        PricingService::new_with_product_catalog_read_runtime(db.clone(), events, runtime)
            .with_channel_runtime(Some(rustok_pricing::PricingChannelRuntime::from(
                rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
            )));
    (db, pricing, tenant, product, sku, revision)
}

fn batch_price(
    currency: &str,
    amount: Decimal,
    channel: Option<Uuid>,
) -> rustok_commerce_foundation::dto::PriceInput {
    rustok_commerce_foundation::dto::PriceInput {
        currency_code: currency.into(),
        channel_id: channel,
        channel_slug: None,
        amount,
        compare_at_amount: None,
    }
}

#[tokio::test]
async fn selected_product_revision_references_last_unscoped_batch_event_once() {
    use rustok_product::entities::product_variant;
    let (db, service, tenant, product, sku, selected) = catalog_price_revision_fixture(false).await;
    let channel = Uuid::new_v4();
    seed_pricing_channel(&db, tenant, channel, "web").await;
    let before = product_variant::Entity::find_by_id(sku)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let actor = Uuid::new_v4();
    service
        .set_prices(
            tenant,
            actor,
            sku,
            vec![
                batch_price("USD", dec!(10), None),
                batch_price("EUR", dec!(20), None),
                batch_price("USD", dec!(30), Some(channel)),
            ],
        )
        .await
        .unwrap();

    let changes = selected.changes.lock().unwrap().clone();
    assert_eq!(changes.len(), 1);
    let change = changes[0];
    assert_eq!(
        (
            change.tenant_id,
            change.product_id,
            change.variant_id,
            change.actor_id
        ),
        (tenant, product, sku, actor)
    );
    let event = rustok_outbox::entity::Entity::find_by_id(change.price_event_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let event: rustok_events::EventEnvelope = serde_json::from_value(event.payload).unwrap();
    assert!(
        matches!(event.event, DomainEvent::PriceUpdated { currency, new_amount: 2000, .. } if currency == "EUR")
    );
    let after = product_variant::Entity::find_by_id(sku)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(after.index_revision, before.index_revision + 1);
    // Scoped-only authoring still publishes its own Pricing event, but does
    // not call the Product revision participant or change the catalog counters.
    service
        .set_prices(
            tenant,
            actor,
            sku,
            vec![batch_price("USD", dec!(31), Some(channel))],
        )
        .await
        .unwrap();
    assert_eq!(selected.changes.lock().unwrap().len(), 1);
    let scoped = product_variant::Entity::find_by_id(sku)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (scoped.revision, scoped.index_revision),
        (after.revision, after.index_revision)
    );
    assert_eq!(
        service.get_price(tenant, sku, "USD").await.unwrap(),
        Some(dec!(10))
    );
    assert_eq!(
        service.get_price(tenant, sku, "EUR").await.unwrap(),
        Some(dec!(20))
    );

    // Exercise the canonical in-process write facade with the same selected
    // Product participant, not just the legacy PricingService entrypoints.
    let events = support::outbox_event_bus(&db);
    let runtime = rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events.clone())
        .with_catalog_price_revision_port(selected.clone());
    let port = rustok_pricing::in_process_pricing_write_port(db.clone(), events, runtime, None);
    let context = rustok_api::PortContext::new(
        tenant.to_string(),
        rustok_api::PortActor::user(actor.to_string()),
        "en",
        "selected-pricing-write",
    )
    .with_idempotency_key("selected-pricing-write")
    .with_deadline(std::time::Duration::from_secs(2));
    let saved = port
        .upsert_variant_price(
            context,
            rustok_pricing::UpsertVariantPriceRequest {
                expected_price: None,
                variant_id: sku,
                price_list_id: None,
                currency_code: "USD".into(),
                amount: dec!(12),
                compare_at_amount: None,
                channel_id: None,
                channel_slug: None,
                min_quantity: None,
                max_quantity: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(saved.amount, dec!(12));
    assert_eq!(selected.changes.lock().unwrap().len(), 2);
    assert_eq!(
        service.get_price(tenant, sku, "USD").await.unwrap(),
        Some(dec!(12))
    );
}

#[tokio::test]
async fn selected_product_revision_failure_rolls_back_single_and_batch_price_outbox_and_revision() {
    use rustok_product::entities::product_variant;
    let (db, service, tenant, _, sku, selected) = catalog_price_revision_fixture(true).await;
    let before = product_variant::Entity::find_by_id(sku)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let event_count = rustok_outbox::entity::Entity::find()
        .count(&db)
        .await
        .unwrap();
    let actor = Uuid::new_v4();
    assert!(
        service
            .set_price(tenant, actor, sku, "USD", dec!(10), None)
            .await
            .is_err()
    );
    assert_eq!(
        service.get_price(tenant, sku, "USD").await.unwrap(),
        Some(dec!(99.99))
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        event_count
    );

    assert!(
        service
            .set_prices(
                tenant,
                actor,
                sku,
                vec![
                    batch_price("USD", dec!(11), None),
                    batch_price("EUR", dec!(20), None),
                ]
            )
            .await
            .is_err()
    );
    assert_eq!(
        service.get_price(tenant, sku, "USD").await.unwrap(),
        Some(dec!(99.99))
    );
    assert_eq!(service.get_price(tenant, sku, "EUR").await.unwrap(), None);
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        event_count
    );
    let after = product_variant::Entity::find_by_id(sku)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (after.revision, after.index_revision),
        (before.revision, before.index_revision)
    );
    let changes = selected.changes.lock().unwrap().clone();
    assert_eq!(changes.len(), 2);
    for change in changes {
        assert!(
            rustok_outbox::entity::Entity::find_by_id(change.price_event_id)
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
    }
}

struct ForeignPricingReference;

#[async_trait::async_trait]
impl rustok_product_ports::ProductVariantPricingReferencePort for ForeignPricingReference {
    type Transaction = sea_orm::DatabaseTransaction;
    type StorageError = sea_orm::DbErr;

    async fn read_variant_parents_in_tx(
        &self,
        _: &Self::Transaction,
        _: Uuid,
        ids: &[Uuid],
    ) -> Result<Vec<rustok_product_ports::ProductVariantParentReference>, Self::StorageError> {
        Ok(ids
            .iter()
            .map(
                |&variant_id| rustok_product_ports::ProductVariantParentReference {
                    tenant_id: Uuid::new_v4(),
                    product_id: Uuid::new_v4(),
                    variant_id,
                },
            )
            .collect())
    }
    async fn lock_variant_for_pricing_in_tx(
        &self,
        _: &Self::Transaction,
        _: Uuid,
        variant_id: Uuid,
    ) -> Result<Option<rustok_product_ports::ProductVariantParentReference>, Self::StorageError>
    {
        Ok(Some(rustok_product_ports::ProductVariantParentReference {
            tenant_id: Uuid::new_v4(),
            product_id: Uuid::new_v4(),
            variant_id,
        }))
    }
}

#[tokio::test]
async fn missing_or_foreign_selected_product_authority_never_falls_back_to_local_rows() {
    let (db, real, tenant, _, sku, selected) = catalog_price_revision_fixture(false).await;
    let events = support::outbox_event_bus(&db);
    let catalog = Arc::new(CatalogService::new(db.clone(), events.clone()));
    let runtime = || {
        rustok_product::ProductCatalogReadRuntime::new(
            catalog.clone(),
            rustok_product::ProductCatalogReadProfile::EmbeddedNative,
        )
    };
    let absent = PricingService::new_with_product_catalog_read_runtime(
        db.clone(),
        events.clone(),
        runtime(),
    );
    let missing_revision = PricingService::new_with_product_catalog_read_runtime(
        db.clone(),
        events.clone(),
        runtime().with_variant_pricing_reference_port(
            rustok_product::in_process_product_variant_pricing_reference_port(),
        ),
    );
    let foreign = PricingService::new_with_product_catalog_read_runtime(
        db.clone(),
        events,
        runtime()
            .with_variant_pricing_reference_port(Arc::new(ForeignPricingReference))
            .with_catalog_price_revision_port(selected.clone()),
    );
    let before = rustok_outbox::entity::Entity::find()
        .count(&db)
        .await
        .unwrap();
    let actor = Uuid::new_v4();
    for rejected in [&absent, &missing_revision, &foreign] {
        assert!(
            rejected
                .set_price(tenant, actor, sku, "USD", dec!(10), None)
                .await
                .is_err()
        );
    }
    assert!(absent.get_price(tenant, sku, "USD").await.is_err());
    assert!(foreign.get_variant_prices(tenant, sku).await.is_err());
    assert_eq!(
        real.get_price(tenant, sku, "USD").await.unwrap(),
        Some(dec!(99.99))
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        before
    );
    assert!(selected.changes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn pricing_public_receipts_compare_locked_state_and_publish_only_actual_owner_facts() {
    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use rustok_pricing_ports::{
        ApplyVariantDiscountRequest, ExpectedPriceListState, ExpectedPriceState, PricingWritePort,
        SetPriceListPercentageRuleRequest, SetPriceListScopeRequest, UpsertVariantPriceRequest,
    };
    let (db, owner, tenant, _, sku, selected) = catalog_price_revision_fixture(false).await;
    let actor = Uuid::new_v4();
    let ctx = |key: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "durable-pricing",
        )
        .with_idempotency_key(key)
        .with_deadline(std::time::Duration::from_secs(5))
    };
    let initial = owner
        .get_variant_prices(tenant, sku)
        .await
        .unwrap()
        .into_iter()
        .find(|price| price.currency_code == "USD" && price.price_list_id.is_none())
        .unwrap();
    let old_state = ExpectedPriceState::Present {
        amount: initial.amount,
        compare_at_amount: initial.compare_at_amount,
    };
    let upsert = UpsertVariantPriceRequest {
        expected_price: Some(old_state.clone()),
        variant_id: sku,
        price_list_id: None,
        currency_code: "USD".into(),
        amount: dec!(120),
        compare_at_amount: None,
        channel_id: None,
        channel_slug: None,
        min_quantity: None,
        max_quantity: None,
    };
    let saved = PricingWritePort::upsert_variant_price(&owner, ctx("price"), upsert.clone())
        .await
        .unwrap();
    assert_eq!(saved.amount, dec!(120));
    let repeat = PricingWritePort::upsert_variant_price(&owner, ctx("price"), upsert.clone())
        .await
        .unwrap();
    assert_eq!(repeat.amount, saved.amount);
    let events = support::outbox_event_bus(&db);
    let unavailable = PricingService::new_with_product_catalog_read_runtime(
        db.clone(),
        events.clone(),
        rustok_product::ProductCatalogReadRuntime::new(
            Arc::new(CatalogService::new(db.clone(), events.clone())),
            rustok_product::ProductCatalogReadProfile::EmbeddedNative,
        ),
    );
    let replay = PricingWritePort::upsert_variant_price(&unavailable, ctx("price"), upsert.clone())
        .await
        .unwrap();
    assert_eq!(replay.amount, saved.amount);
    let changed = UpsertVariantPriceRequest {
        amount: dec!(121),
        ..upsert.clone()
    };
    assert_eq!(
        PricingWritePort::upsert_variant_price(&owner, ctx("price"), changed.clone())
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    assert_eq!(
        PricingWritePort::upsert_variant_price(&owner, ctx("stale"), changed)
            .await
            .unwrap_err()
            .code,
        "pricing.state_conflict"
    );
    assert_eq!(selected.changes.lock().unwrap().len(), 1);
    let discount = ApplyVariantDiscountRequest {
        expected_price: Some(ExpectedPriceState::Present {
            amount: dec!(120),
            compare_at_amount: None,
        }),
        variant_id: sku,
        price_list_id: None,
        currency_code: "USD".into(),
        discount_percent: dec!(10),
        channel_id: None,
        channel_slug: None,
    };
    let first = PricingWritePort::apply_variant_discount(&owner, ctx("discount"), discount.clone())
        .await
        .unwrap();
    assert_eq!(first.current_amount, dec!(120));
    assert_eq!(first.adjusted_amount, dec!(108));
    let repeat = PricingWritePort::apply_variant_discount(&owner, ctx("discount"), discount)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        serde_json::to_value(repeat).unwrap()
    );
    assert_eq!(selected.changes.lock().unwrap().len(), 2);

    let list = create_price_list(&db, tenant, "active", None, None).await;
    let list_state = ExpectedPriceListState {
        list_type: "sale".into(),
        channel_id: None,
        channel_slug: None,
        rule_kind: None,
        adjustment_percent: None,
    };
    let rule = SetPriceListPercentageRuleRequest {
        expected_list: Some(list_state.clone()),
        price_list_id: list,
        adjustment_percent: Some(dec!(10)),
        fallback_locale: Some("en".into()),
    };
    let first = PricingWritePort::set_price_list_percentage_rule(&owner, ctx("rule"), rule.clone())
        .await
        .unwrap();
    let repeat =
        PricingWritePort::set_price_list_percentage_rule(&owner, ctx("rule"), rule.clone())
            .await
            .unwrap();
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        serde_json::to_value(repeat).unwrap()
    );
    assert_eq!(
        PricingWritePort::set_price_list_percentage_rule(&owner, ctx("stale-rule"), rule)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    owner
        .set_price_list_tier(tenant, actor, sku, list, "USD", dec!(90), None, None, None)
        .await
        .unwrap();
    let channel = Uuid::new_v4();
    seed_pricing_channel(&db, tenant, channel, "web").await;
    let scope = SetPriceListScopeRequest {
        expected_list: Some(ExpectedPriceListState {
            rule_kind: Some("percentage_discount".into()),
            adjustment_percent: Some(dec!(10)),
            ..list_state
        }),
        price_list_id: list,
        channel_id: Some(channel),
        channel_slug: Some("web".into()),
    };
    let selected_scope =
        PricingWritePort::set_price_list_scope(&owner, ctx("scope"), scope.clone())
            .await
            .unwrap();
    assert_eq!(selected_scope.channel_id, Some(channel));
    let repeat = PricingWritePort::set_price_list_scope(&owner, ctx("scope"), scope.clone())
        .await
        .unwrap();
    assert_eq!(repeat.channel_id, Some(channel));
    assert_eq!(
        PricingWritePort::set_price_list_scope(&owner, ctx("stale-scope"), scope)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Conflict
    );
    // The same list policy update is a contextual owner fact, not a fabricated
    // base-price/SKU revision. The current owner row sees the new scope.
    assert_eq!(selected.changes.lock().unwrap().len(), 2);
    assert_eq!(
        owner
            .get_variant_prices(tenant, sku)
            .await
            .unwrap()
            .into_iter()
            .find(|price| price.price_list_id == Some(list))
            .unwrap()
            .channel_id,
        Some(channel)
    );
    let rows = rustok_outbox::entity::Entity::find()
        .filter(rustok_outbox::entity::Column::TenantId.eq(tenant))
        .all(&db)
        .await
        .unwrap();
    for name in [
        "pricing.price_list.scope_changed",
        "pricing.price_list.rule_changed",
    ] {
        let matched: Vec<_> = rows.iter().filter(|row| row.event_type == name).collect();
        assert_eq!(matched.len(), 1);
        let event: rustok_events::ContractEventEnvelope =
            serde_json::from_value(matched[0].payload.clone()).unwrap();
        assert_eq!(event.actor_id(), Some(actor));
    }
}

#[tokio::test]
async fn pricing_public_receipt_failure_rolls_back_price_revision_and_outbox() {
    use rustok_api::{PortActor, PortContext};
    use rustok_pricing_ports::{PricingWritePort, UpsertVariantPriceRequest};
    let (db, owner, tenant, _, sku, selected) = catalog_price_revision_fixture(true).await;
    let old = owner.get_price(tenant, sku, "USD").await.unwrap();
    let before = rustok_outbox::entity::Entity::find()
        .count(&db)
        .await
        .unwrap();
    let actor = Uuid::new_v4();
    let ctx = || {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "rollback",
        )
        .with_idempotency_key("rollback")
        .with_deadline(std::time::Duration::from_secs(5))
    };
    let request = UpsertVariantPriceRequest {
        expected_price: None,
        variant_id: sku,
        price_list_id: None,
        currency_code: "USD".into(),
        amount: dec!(777),
        compare_at_amount: None,
        channel_id: None,
        channel_slug: None,
        min_quantity: None,
        max_quantity: None,
    };
    let error = PricingWritePort::upsert_variant_price(&owner, ctx(), request.clone())
        .await
        .unwrap_err();
    let repeat = PricingWritePort::upsert_variant_price(&owner, ctx(), request)
        .await
        .unwrap_err();
    assert_eq!(error.code, repeat.code);
    assert_eq!(
        selected.changes.lock().unwrap().len(),
        1,
        "terminal failure replay must not run Product again"
    );
    assert_eq!(owner.get_price(tenant, sku, "USD").await.unwrap(), old);
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        before
    );
}

#[tokio::test]
async fn pricing_public_scope_rejects_legacy_foreign_sku_without_mutating_parent_or_child() {
    use rustok_api::{PortActor, PortContext, PortErrorKind};
    use rustok_pricing_ports::{PricingWritePort, SetPriceListScopeRequest};
    let (db, owner, tenant, _, _, _) = catalog_price_revision_fixture(false).await;
    let events = support::outbox_event_bus(&db);
    let (_, catalog) = pricing_fixture(&db, events);
    let (_, foreign_sku) = create_test_product(&catalog, Uuid::new_v4()).await;
    let list = create_price_list(&db, tenant, "active", None, None).await;
    let foreign_price = Uuid::new_v4();
    // Historical independently keyed references can contain an invalid tenant
    // relationship. Scope writes must not mutate such a row.
    entities::price::ActiveModel {
        id: Set(foreign_price),
        variant_id: Set(foreign_sku),
        price_list_id: Set(Some(list)),
        channel_id: Set(None),
        channel_slug: Set(None),
        currency_code: Set("USD".into()),
        region_id: Set(None),
        amount: Set(dec!(90)),
        compare_at_amount: Set(None),
        legacy_amount: Set(Some(90)),
        legacy_compare_at_amount: Set(None),
        min_quantity: Set(None),
        max_quantity: Set(None),
    }
    .insert(&db)
    .await
    .unwrap();
    let channel = Uuid::new_v4();
    seed_pricing_channel(&db, tenant, channel, "web").await;
    let before = rustok_outbox::entity::Entity::find()
        .count(&db)
        .await
        .unwrap();
    let ctx = PortContext::new(
        tenant.to_string(),
        PortActor::user(Uuid::new_v4().to_string()),
        "en",
        "scope",
    )
    .with_idempotency_key("foreign-scope")
    .with_deadline(std::time::Duration::from_secs(5));
    let error = PricingWritePort::set_price_list_scope(
        &owner,
        ctx,
        SetPriceListScopeRequest {
            expected_list: None,
            price_list_id: list,
            channel_id: Some(channel),
            channel_slug: Some("web".into()),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Conflict);
    let parent = entities::price_list::Entity::find_by_id(list)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let child = entities::price::Entity::find_by_id(foreign_price)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(parent.channel_id.is_none() && child.channel_id.is_none());
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        before
    );
}

#[tokio::test]
async fn pricing_public_graphql_keys_distinguish_new_commands_and_replay_explicit_retry() {
    use async_graphql::{EmptySubscription, Schema};
    use rustok_api::{
        AuthContext, HostRuntimeContext, ModuleEffectivePolicyDecisionView,
        ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView, Permission, TenantContext,
        graphql::GraphqlRuntimeInputs,
        module_policy::{
            ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
            SharedModuleEffectivePolicyReader,
        },
    };
    struct Enabled;
    #[async_trait::async_trait]
    impl ModuleEffectivePolicyReader for Enabled {
        async fn resolve(
            &self,
            _: Uuid,
        ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
            Ok(ModuleEffectivePolicyView {
                policy_revision: "pricing-test".into(),
                decisions: vec![ModuleEffectivePolicyDecisionView {
                    module_slug: "commerce".into(),
                    enabled: true,
                    selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                    policy_revision: "pricing-test".into(),
                    denial_reasons: vec![],
                }],
            })
        }
    }
    let (db, owner, tenant, _, sku, selected) = catalog_price_revision_fixture(false).await;
    let writer: Arc<dyn rustok_pricing_ports::PricingWritePort> = Arc::new(owner);
    let tenant_context = TenantContext {
        id: tenant,
        name: "test".into(),
        slug: "test".into(),
        domain: None,
        settings: Default::default(),
        default_locale: "en".into(),
        is_active: true,
    };
    let auth = AuthContext {
        tenant_id: tenant,
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        permissions: vec![Permission::PRODUCTS_UPDATE],
        scopes: vec![],
        client_id: None,
        grant_type: "session".into(),
    };
    let disconnected = DatabaseConnection::default();
    let host = HostRuntimeContext::new(disconnected.clone())
        .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(Enabled)))
        .with_shared_value(Some(writer.clone()));
    let schema = Schema::build(
        rustok_commerce::graphql::CommerceQuery,
        rustok_commerce::graphql::CommerceMutation::default(),
        EmptySubscription,
    )
    .data(disconnected)
    .data(support::outbox_event_bus(&db))
    .data(tenant_context)
    .data(auth)
    .data(GraphqlRuntimeInputs::new(host))
    .finish();
    let query = |amount: &str, key: &str| {
        format!(
            r#"mutation {{ updateAdminPricingVariantPrice(tenantId:"{tenant}", variantId:"{sku}", {key} input:{{currencyCode:"USD",amount:"{amount}"}}) {{ amount }} }}"#
        )
    };
    for amount in ["201", "202"] {
        let result = schema.execute(query(amount, "")).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(
            result.data.into_json().unwrap()["updateAdminPricingVariantPrice"]["amount"],
            amount
        );
    }
    let explicit = "idempotencyKey: \"stable\",";
    for _ in 0..2 {
        let result = schema.execute(query("203", explicit)).await;
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(
            result.data.into_json().unwrap()["updateAdminPricingVariantPrice"]["amount"],
            "203"
        );
    }
    let conflict = schema.execute(query("204", explicit)).await;
    assert!(!conflict.errors.is_empty());
    assert_eq!(
        selected.changes.lock().unwrap().len(),
        3,
        "two new legacy commands and one stable command"
    );
}

#[tokio::test]
async fn pricing_policy_receipt_releases_after_known_rollback_and_retries_same_key() {
    use rustok_api::{PortActor, PortContext};
    use rustok_pricing_ports::{
        ExpectedPriceListState, PricingWritePort, SetPriceListPercentageRuleRequest,
    };
    let (db, owner, tenant, _, _, _) = catalog_price_revision_fixture(false).await;
    let list = create_price_list(&db, tenant, "active", None, None).await;
    let actor = Uuid::new_v4();
    let ctx = |key: &str| {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "policy-retry",
        )
        .with_idempotency_key(key)
        .with_deadline(std::time::Duration::from_secs(5))
    };
    let initial = ExpectedPriceListState {
        list_type: "sale".into(),
        channel_id: None,
        channel_slug: None,
        rule_kind: None,
        adjustment_percent: None,
    };
    let request = SetPriceListPercentageRuleRequest {
        expected_list: Some(initial.clone()),
        price_list_id: list,
        adjustment_percent: Some(dec!(12)),
        fallback_locale: None,
    };
    let events = rustok_core::events::TransactionalEventBus::read_only();
    let no_outbox = PricingService::new_with_product_catalog_read_runtime(
        db.clone(),
        events.clone(),
        rustok_product::ProductCatalogReadRuntime::in_process(db.clone(), events),
    );
    let before = rustok_outbox::entity::Entity::find()
        .count(&db)
        .await
        .unwrap();
    let error = PricingWritePort::set_price_list_percentage_rule(
        &no_outbox,
        ctx("policy"),
        request.clone(),
    )
    .await
    .unwrap_err();
    assert!(error.retryable);
    assert!(
        entities::price_list::Entity::find_by_id(list)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .adjustment_percent
            .is_none()
    );
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        before
    );
    let saved = PricingWritePort::set_price_list_percentage_rule(&owner, ctx("policy"), request)
        .await
        .unwrap();
    assert_eq!(saved.adjustment_percent, Some(dec!(12)));
    let no_change = SetPriceListPercentageRuleRequest {
        expected_list: Some(ExpectedPriceListState {
            rule_kind: Some("percentage_discount".into()),
            adjustment_percent: Some(dec!(12)),
            ..initial
        }),
        price_list_id: list,
        adjustment_percent: Some(dec!(12)),
        fallback_locale: None,
    };
    PricingWritePort::set_price_list_percentage_rule(&owner, ctx("no-change"), no_change)
        .await
        .unwrap();
    assert_eq!(
        rustok_outbox::entity::Entity::find()
            .count(&db)
            .await
            .unwrap(),
        before + 1,
        "one actual policy change"
    );
}
