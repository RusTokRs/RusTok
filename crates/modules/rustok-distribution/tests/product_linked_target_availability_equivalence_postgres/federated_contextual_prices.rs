//! Contextual price comparison stays with the native Pricing owner.
use chrono::{DateTime, FixedOffset};
use rustok_distribution::pricing_index::{
    ContextualPriceComparisonError, ContextualPriceSelection, prepare_contextual_price_comparison,
};
use rustok_pricing::PriceResolutionContext;

use super::*;

pub(super) async fn exercise(
    owner: &DatabaseConnection,
    pricing: &PricingService,
    context: &PortContext,
) -> TestResult<()> {
    const REGION: Uuid = Uuid::from_u128(862);
    const LIST: Uuid = Uuid::from_u128(863);
    const EXPIRED: Uuid = Uuid::from_u128(864);
    owner.execute_unprepared(&format!(
        "INSERT INTO regions (id, tenant_id, currency_code)
         VALUES ('{REGION}', '{TENANT_ID}', 'USD');
         INSERT INTO price_lists (id, tenant_id, type, status, starts_at, ends_at, channel_id, channel_slug)
         VALUES
            ('{LIST}', '{TENANT_ID}', 'override', 'active',
                now() - interval '1 hour', now() + interval '1 hour', '{CHANNEL_A_ID}', '{CHANNEL}'),
            ('{EXPIRED}', '{TENANT_ID}', 'override', 'active',
                now() - interval '2 hours', now() - interval '1 hour', '{CHANNEL_A_ID}', '{CHANNEL}');
         INSERT INTO prices (id, variant_id, price_list_id, currency_code, amount, amount_decimal,
            channel_id, channel_slug, region_id, min_quantity)
         VALUES
            ('{}', '{VARIANT_A_ID}', '{LIST}', 'USD', 700, 7.00, '{CHANNEL_A_ID}', '{CHANNEL}', '{REGION}', 2),
            ('{}', '{EXTRA_VARIANT_ID}', '{LIST}', 'USD', 100, 1.00, '{CHANNEL_A_ID}', '{CHANNEL}', '{REGION}', 2);",
        Uuid::from_u128(865), Uuid::from_u128(866),
    )).await?;
    let ends = owner
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!("SELECT ends_at FROM price_lists WHERE id = '{LIST}'"),
        ))
        .await?
        .ok_or("missing contextual price list")?
        .try_get::<DateTime<FixedOffset>>("", "ends_at")?
        .with_timezone(&chrono::Utc);
    let candidates = BTreeMap::from([
        (VARIANT_A_ID, PRODUCT_A_ID),
        (VARIANT_B_ID, PRODUCT_B_ID),
        (EXTRA_VARIANT_ID, PRODUCT_A_ID),
    ]);
    // The rival SKU is stocked but does not satisfy the other SKU predicates.
    let selected = BTreeSet::from([VARIANT_A_ID, VARIANT_B_ID]);
    let scope = PriceResolutionContext {
        currency_code: CURRENCY.to_owned(),
        region_id: Some(REGION),
        price_list_id: Some(LIST),
        channel_id: Some(CHANNEL_A_ID),
        channel_slug: Some(CHANNEL.to_owned()),
        quantity: Some(2),
    };
    let compare = |price_scope, ceiling| {
        prepare_contextual_price_comparison(
            pricing,
            context.clone(),
            ContextualPriceSelection {
                candidates: &candidates,
                eligible_skus: &selected,
                pricing: price_scope,
                ceiling,
            },
        )
    };
    let sale = compare(scope.clone(), None).await?;
    assert_eq!(sale.valid_before(), Some(ends));
    let expected = [
        (Decimal::new(700, 2), PRODUCT_A_ID),
        (Decimal::new(1525, 2), PRODUCT_B_ID),
    ];
    // At the last instant the same complete order and total are still admitted.
    assert_eq!(
        sale.order_at(ends - chrono::Duration::microseconds(1))?,
        &expected
    );
    assert!(matches!(
        sale.order_at(ends),
        Err(ContextualPriceComparisonError::OutsideWindow)
    ));
    assert!(matches!(
        sale.order_at(sale.observed_at() - chrono::Duration::microseconds(1)),
        Err(ContextualPriceComparisonError::OutsideWindow)
    ));

    let filtered = compare(scope.clone(), Some(Decimal::new(8, 0))).await?;
    assert_eq!(filtered.order_at(filtered.observed_at())?, &expected[..1]);
    let regular = [
        (Decimal::new(1525, 2), PRODUCT_B_ID),
        (Decimal::new(2250, 2), PRODUCT_A_ID),
    ];
    for unqualified in [
        PriceResolutionContext {
            quantity: Some(1),
            ..scope.clone()
        },
        PriceResolutionContext {
            region_id: None,
            ..scope.clone()
        },
        PriceResolutionContext {
            price_list_id: None,
            ..scope.clone()
        },
    ] {
        let result = compare(unqualified, None).await?;
        assert_eq!(result.order_at(result.observed_at())?, &regular);
    }
    for invalid in [
        PriceResolutionContext {
            price_list_id: Some(EXPIRED),
            ..scope.clone()
        },
        PriceResolutionContext {
            currency_code: "EUR".to_owned(),
            ..scope.clone()
        },
        PriceResolutionContext {
            channel_id: Some(CHANNEL_B_ID),
            channel_slug: Some("beta".to_owned()),
            ..scope
        },
    ] {
        assert!(matches!(
            compare(invalid, None).await,
            Err(ContextualPriceComparisonError::Pricing(_))
        ));
    }
    #[allow(clippy::print_stdout)]
    {
        println!("M8 native list, region and quantity change order; exact expiry refuses reuse");
    }
    Ok(())
}
