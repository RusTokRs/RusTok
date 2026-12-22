use super::*;
use rust_decimal::Decimal;

fn candidate(
    id: u128,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
    region_id: Option<Uuid>,
    min_quantity: Option<i32>,
    max_quantity: Option<i32>,
    amount: i64,
) -> price::Model {
    price::Model {
        id: Uuid::from_u128(id),
        variant_id: Uuid::from_u128(100),
        price_list_id: None,
        channel_id,
        channel_slug: channel_slug.map(str::to_owned),
        currency_code: "USD".to_owned(),
        region_id,
        amount: Decimal::new(amount, 0),
        compare_at_amount: None,
        legacy_amount: None,
        legacy_compare_at_amount: None,
        min_quantity,
        max_quantity,
    }
}

fn initial_price(variant_id: Uuid) -> InitialPrice {
    InitialPrice {
        variant_id,
        channel_id: None,
        channel_slug: None,
        currency_code: "USD".to_owned(),
        amount: Decimal::new(1000, 2),
        compare_at_amount: None,
    }
}

#[test]
fn channel_id_only_initial_price_is_canonicalized_for_storefront_selection() {
    let channel_id = Uuid::from_u128(2);
    let mut price = initial_price(Uuid::from_u128(100));
    price.channel_id = Some(channel_id);

    canonicalize_initial_price_channel_scope(&mut price, Some((channel_id, "web".to_owned())));

    assert_eq!(price.channel_id, Some(channel_id));
    assert_eq!(price.channel_slug.as_deref(), Some("web"));

    let model = candidate(
        1,
        price.channel_id,
        price.channel_slug.as_deref(),
        None,
        None,
        None,
        10,
    );
    let selected = select_storefront_list_price_candidates(vec![&model], Some((channel_id, "web")));
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, model.id);
}

#[test]
fn channel_slug_only_initial_price_is_canonicalized_with_channel_id() {
    let channel_id = Uuid::from_u128(2);
    let mut price = initial_price(Uuid::from_u128(100));
    price.channel_slug = Some(" WEB ".to_owned());

    canonicalize_initial_price_channel_scope(&mut price, Some((channel_id, "web".to_owned())));

    assert_eq!(price.channel_id, Some(channel_id));
    assert_eq!(price.channel_slug.as_deref(), Some("web"));
}

#[test]
fn unscoped_initial_price_keeps_both_channel_aliases_empty() {
    let mut price = initial_price(Uuid::from_u128(100));
    canonicalize_initial_price_channel_scope(&mut price, None);

    assert_eq!(price.channel_id, None);
    assert_eq!(price.channel_slug, None);
}

#[test]
fn catalog_price_storage_overflow_is_a_product_validation_refusal() {
    let mut price = InitialPrice {
        variant_id: Uuid::from_u128(100),
        channel_id: None,
        channel_slug: None,
        currency_code: "USD".to_owned(),
        amount: Decimal::new(10_000_000_000, 0),
        compare_at_amount: None,
    };
    assert!(matches!(
        validate_catalog_price_precision(std::slice::from_ref(&price)),
        Err(ProductError::Validation(_))
    ));
    price.amount = Decimal::ONE;
    price.compare_at_amount = Some(Decimal::new(10_000_000_000, 0));
    assert!(matches!(
        validate_catalog_price_precision(std::slice::from_ref(&price)),
        Err(ProductError::Validation(_))
    ));
    price.compare_at_amount = None;
    assert!(validate_catalog_price_precision(&[price]).is_ok());
}

#[test]
fn catalog_base_price_order_keeps_usd_primary_and_sorts_remaining_currencies() {
    let usd = candidate(1, None, None, None, None, None, 10);
    let eur = price::Model {
        currency_code: "EUR".to_owned(),
        ..candidate(2, None, None, None, None, None, 9)
    };
    let gbp = price::Model {
        currency_code: "GBP".to_owned(),
        ..candidate(3, None, None, None, None, None, 8)
    };
    let mut models = vec![gbp, eur, usd];

    sort_catalog_base_prices(&mut models);

    assert_eq!(
        models
            .iter()
            .map(|model| model.currency_code.as_str())
            .collect::<Vec<_>>(),
        vec!["USD", "EUR", "GBP"]
    );
}

#[test]
fn channel_id_only_price_is_not_used_as_channel_neutral_fallback() {
    let channel_only = candidate(1, Some(Uuid::from_u128(2)), None, None, None, None, 5);
    let neutral = candidate(3, None, None, None, None, None, 10);

    let selected = select_storefront_list_price_candidates(vec![&channel_only, &neutral], None);

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, neutral.id);
}

#[test]
fn matching_channel_price_precedes_neutral_and_other_channel_prices() {
    let matching = candidate(
        1,
        Some(Uuid::from_u128(2)),
        Some("web"),
        None,
        None,
        None,
        12,
    );
    let other = candidate(
        2,
        Some(Uuid::from_u128(3)),
        Some("mobile"),
        None,
        None,
        None,
        5,
    );
    let neutral = candidate(3, None, None, None, None, None, 10);

    let selected = select_storefront_list_price_candidates(
        vec![&matching, &other, &neutral],
        Some((Uuid::from_u128(2), "web")),
    );

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, matching.id);
}

#[test]
fn channel_precedence_is_independent_for_each_sku() {
    let scoped = candidate(
        1,
        Some(Uuid::from_u128(2)),
        Some("web"),
        None,
        None,
        None,
        12,
    );
    let shadowed = candidate(2, None, None, None, None, None, 1);
    let other_sku = price::Model {
        variant_id: Uuid::from_u128(101),
        ..candidate(3, None, None, None, None, None, 8)
    };
    let selected = select_storefront_list_price(
        vec![&scoped, &shadowed, &other_sku],
        Some("USD"),
        Some((Uuid::from_u128(2), "web")),
    )
    .expect("other SKU has an eligible base price");
    assert_eq!(selected.id, other_sku.id);
}

#[test]
fn channel_precedence_does_not_hide_another_currency() {
    let scoped = candidate(
        1,
        Some(Uuid::from_u128(2)),
        Some("web"),
        None,
        None,
        None,
        12,
    );
    let eur = price::Model {
        currency_code: "EUR".to_owned(),
        ..candidate(2, None, None, None, None, None, 8)
    };
    assert!(
        select_storefront_list_price(vec![&scoped, &eur], None, Some((Uuid::from_u128(2), "web")))
            .is_none()
    );
    assert_eq!(
        select_storefront_list_price(
            vec![&scoped, &eur],
            Some("EUR"),
            Some((Uuid::from_u128(2), "web"))
        )
        .expect("EUR base price")
        .id,
        eur.id,
    );
}

#[test]
fn sku_base_projection_retains_all_currencies_and_channel_precedence() {
    let channel = Uuid::from_u128(2);
    let other = Uuid::from_u128(3);
    let rows = vec![
        candidate(1, Some(channel), Some("web"), None, None, None, 12),
        candidate(2, None, None, None, None, None, 1),
        candidate(3, Some(other), Some("mobile"), None, None, None, 2),
        price::Model {
            currency_code: "EUR".into(),
            ..candidate(4, None, None, None, None, None, 8)
        },
        price::Model {
            variant_id: Uuid::from_u128(101),
            ..candidate(5, None, None, None, None, None, 9)
        },
        candidate(
            6,
            Some(channel),
            Some("web"),
            Some(Uuid::from_u128(99)),
            None,
            None,
            1,
        ),
        candidate(7, Some(channel), Some("web"), None, Some(2), None, 1),
        price::Model {
            price_list_id: Some(Uuid::from_u128(99)),
            ..candidate(8, Some(channel), Some("web"), None, None, None, 1)
        },
    ];
    let result = select_storefront_variant_base_price_rows(&rows, Some((channel, "web"))).unwrap();
    assert_eq!(
        result.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![Uuid::from_u128(4), Uuid::from_u128(1), Uuid::from_u128(5)]
    );
    let neutral = select_storefront_variant_base_price_rows(&rows, None).unwrap();
    assert_eq!(
        neutral.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![Uuid::from_u128(4), Uuid::from_u128(2), Uuid::from_u128(5)]
    );
}

#[test]
fn sku_base_projection_refuses_ambiguous_selected_currency() {
    let channel = Uuid::from_u128(2);
    let rows = vec![
        candidate(1, Some(channel), Some("web"), None, None, None, 12),
        candidate(2, Some(channel), Some("web"), None, None, None, 10),
    ];
    assert!(select_storefront_variant_base_price_rows(&rows, Some((channel, "web"))).is_err());
}

#[test]
fn equal_minimum_prices_have_deterministic_sale_metadata() {
    let first = candidate(1, None, None, None, None, None, 10);
    let second = price::Model {
        compare_at_amount: Some(Decimal::new(20, 0)),
        ..candidate(2, None, None, None, None, None, 10)
    };
    for rows in [vec![&first, &second], vec![&second, &first]] {
        assert_eq!(
            select_storefront_list_price(rows, Some("USD"), None)
                .expect("equal minimum")
                .id,
            first.id,
        );
    }
}

#[test]
fn missing_channel_price_does_not_fall_back_to_another_channel() {
    let other_channel = candidate(
        1,
        Some(Uuid::from_u128(3)),
        Some("mobile"),
        None,
        None,
        None,
        5,
    );
    let channel_id_only = candidate(2, Some(Uuid::from_u128(4)), None, None, None, None, 6);

    let selected = select_storefront_list_price_candidates(
        vec![&other_channel, &channel_id_only],
        Some((Uuid::from_u128(2), "web")),
    );

    assert!(selected.is_empty());
}

#[test]
fn missing_channel_price_uses_only_a_channel_neutral_fallback() {
    let other_channel = candidate(
        1,
        Some(Uuid::from_u128(3)),
        Some("mobile"),
        None,
        None,
        None,
        5,
    );
    let neutral = candidate(2, None, None, None, None, None, 10);

    let selected = select_storefront_list_price_candidates(
        vec![&other_channel, &neutral],
        Some((Uuid::from_u128(2), "web")),
    );

    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, neutral.id);
}

#[test]
fn channel_scoped_prices_are_not_selected_without_channel_context() {
    let channel_only = candidate(
        1,
        Some(Uuid::from_u128(2)),
        Some("web"),
        None,
        None,
        None,
        5,
    );

    let selected = select_storefront_list_price_candidates(vec![&channel_only], None);

    assert!(selected.is_empty());
}

#[test]
fn ambiguous_currency_is_not_compared_without_an_explicit_currency() {
    let usd = candidate(1, None, None, None, None, None, 5);
    let eur = price::Model {
        currency_code: "EUR".to_owned(),
        ..candidate(2, None, None, None, None, None, 4)
    };

    assert!(
        select_storefront_list_price(vec![&usd, &eur], None, None).is_none(),
        "different currencies must not be ordered by their numeric amount"
    );
    assert_eq!(
        select_storefront_list_price(vec![&usd, &eur], Some("USD"), None)
            .expect("requested currency")
            .id,
        usd.id
    );
}

#[test]
fn one_currency_can_be_minimized_without_an_explicit_currency() {
    let higher = candidate(1, None, None, None, None, None, 12);
    let lower = candidate(2, None, None, None, None, None, 8);

    let selected = select_storefront_list_price(vec![&higher, &lower], None, None)
        .expect("one-currency list price");

    assert_eq!(selected.id, lower.id);
}

#[test]
fn region_and_quantity_tiers_are_not_list_price_candidates_without_context() {
    let base = candidate(1, None, None, None, None, None, 10);
    let regional = candidate(2, None, None, Some(Uuid::from_u128(3)), None, None, 8);
    let min_tier = candidate(4, None, None, None, Some(2), None, 7);
    let max_tier = candidate(5, None, None, None, None, Some(4), 6);

    assert!(is_storefront_list_price_candidate(&base));
    assert!(!is_storefront_list_price_candidate(&regional));
    assert!(!is_storefront_list_price_candidate(&min_tier));
    assert!(!is_storefront_list_price_candidate(&max_tier));
}
#[test]
fn price_event_amount_requires_exact_currency_minor_units() {
    assert_eq!(
        price_event_amount(Decimal::new(1234, 2), "USD").unwrap(),
        1234
    );
    assert!(price_event_amount(Decimal::new(12345, 3), "USD").is_err());
}

#[test]
fn price_event_successor_uses_the_persisted_exact_amount() {
    let authored = initial_price(Uuid::from_u128(100));
    let saved = price::Model {
        amount: authored.amount,
        compare_at_amount: authored.compare_at_amount,
        ..candidate(1, None, None, None, None, None, 0)
    };

    assert_eq!(price_event_successor(&saved, &authored).unwrap(), 1000);

    let mismatched = price::Model {
        amount: Decimal::new(1100, 2),
        ..saved
    };
    assert!(price_event_successor(&mismatched, &authored).is_err());
}

#[test]
fn reused_slug_does_not_admit_another_channels_price() {
    let retired = candidate(
        1,
        Some(Uuid::from_u128(3)),
        Some("web"),
        None,
        None,
        None,
        1,
    );
    let contradictory = candidate(
        2,
        Some(Uuid::from_u128(2)),
        Some("mobile"),
        None,
        None,
        None,
        2,
    );
    let neutral = candidate(3, None, None, None, None, None, 10);
    let id_only = candidate(4, Some(Uuid::from_u128(2)), None, None, None, None, 12);
    let scope = Some((Uuid::from_u128(2), "web"));
    let selected =
        select_storefront_list_price_candidates(vec![&retired, &contradictory, &neutral], scope);
    assert_eq!(
        selected.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![neutral.id]
    );
    let selected =
        select_storefront_list_price_candidates(vec![&retired, &neutral, &id_only], scope);
    assert_eq!(
        selected.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![id_only.id]
    );
}

#[tokio::test]
async fn selected_channel_reference_reader_preserves_projection_and_preview_storage_views() {
    use rustok_channel_ports::{ChannelIdentity, ChannelReferenceReadError, ChannelSelection};
    use sea_orm::{ActiveModelTrait, ConnectionTrait, Set, Statement, TransactionTrait};

    struct Reader {
        tenant: Uuid,
        channel: Uuid,
        wrong_slug: bool,
        expects_transaction: bool,
    }

    #[async_trait]
    impl ChannelReferenceReadPort for Reader {
        async fn read_channel_reference(
            &self,
            view: ChannelReferenceConnection<'_>,
            tenant_id: Uuid,
            selector: ChannelSelection,
        ) -> Result<ChannelIdentity, ChannelReferenceReadError> {
            assert_eq!(tenant_id, self.tenant);
            assert_eq!(selector, ChannelSelection::Slug("web".into()));
            let marker = match view {
                ChannelReferenceConnection::Transaction(txn) if self.expects_transaction => {
                    txn.query_one_raw(Statement::from_string(
                        txn.get_database_backend(),
                        "SELECT marker FROM reference_probe",
                    ))
                    .await
                }
                ChannelReferenceConnection::Connection(db) if !self.expects_transaction => {
                    db.query_one_raw(Statement::from_string(
                        db.get_database_backend(),
                        "SELECT marker FROM reference_probe",
                    ))
                    .await
                }
                _ => panic!("Pricing replaced the caller's storage view"),
            };
            assert!(marker.unwrap().is_some());
            Ok(ChannelIdentity {
                id: self.channel,
                slug: if self.wrong_slug { "other" } else { "web" }.into(),
            })
        }
    }

    // No local Channel storage: the selected reader is the only authority.
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    crate::ensure_pricing_tables(&db).await.unwrap();
    db.execute_unprepared(
        "CREATE TABLE product_variants (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL);
         CREATE TABLE reference_probe (marker INT);",
    )
    .await
    .unwrap();
    let tenant = Uuid::new_v4();
    let channel = Uuid::new_v4();
    let product = Uuid::new_v4();
    let variant = Uuid::new_v4();
    let txn = db.begin().await.unwrap();
    txn.execute_unprepared("INSERT INTO reference_probe VALUES (1)")
        .await
        .unwrap();
    txn.execute_raw(Statement::from_sql_and_values(
        db.get_database_backend(),
        "INSERT INTO product_variants (id, tenant_id) VALUES (?, ?)",
        [variant.into(), tenant.into()],
    ))
    .await
    .unwrap();
    for (selected, slug, amount) in [
        (None, None, Decimal::new(20, 0)),
        (Some(channel), Some("web".into()), Decimal::new(15, 0)),
        (Some(Uuid::new_v4()), Some("web".into()), Decimal::ONE),
    ] {
        price::ActiveModel {
            id: Set(Uuid::new_v4()),
            variant_id: Set(variant),
            channel_id: Set(selected),
            channel_slug: Set(slug),
            amount: Set(amount),
            currency_code: Set("USD".into()),
            ..Default::default()
        }
        .insert(&txn)
        .await
        .unwrap();
    }
    let adapter = |wrong_slug| {
        PricingProductPricingPortAdapter::new(
            db.clone(),
            rustok_test_utils::mock_transactional_event_bus(),
        )
        .with_channel_runtime(Some(crate::PricingChannelRuntime::from(
            rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
        )))
        .with_channel_reference_read(Arc::new(Reader {
            tenant,
            channel,
            wrong_slug,
            expects_transaction: true,
        }))
    };
    let products = HashMap::from([(variant, product)]);
    let rows = adapter(false)
        .load_storefront_list_prices(
            PricingConnection::Transaction(&txn),
            &products,
            &[variant],
            Some("USD"),
            Some("WEB"),
        )
        .await
        .unwrap();
    assert_eq!(rows[&product].amount, Decimal::new(15, 0));

    let error = adapter(true)
        .load_storefront_list_prices(
            PricingConnection::Transaction(&txn),
            &products,
            &[variant],
            Some("USD"),
            Some("web"),
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("inconsistent identity"));
    txn.commit().await.unwrap();

    let pricing = crate::PricingService::new(
        db.clone(),
        rustok_test_utils::mock_transactional_event_bus(),
    )
    .with_channel_runtime(Some(crate::PricingChannelRuntime::from(
        rustok_channel::ports::in_process_channel_reference_runtime(db.clone()),
    )))
    .with_channel_reference_read(Arc::new(Reader {
        tenant,
        channel,
        wrong_slug: false,
        expects_transaction: false,
    }));
    let preview = pricing
        .preview_percentage_discount_with_channel(
            variant,
            "USD",
            Decimal::new(10, 0),
            None,
            Some("web".into()),
        )
        .await
        .unwrap();
    assert_eq!(preview.current_amount, Decimal::new(15, 0));
    assert_eq!(preview.adjusted_amount, Decimal::new(1350, 2));
}
