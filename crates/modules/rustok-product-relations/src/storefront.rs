//! Bounded public recommendations from merchant-managed Related and Accessory groups.
//! Relations owns candidate selection and order. Product alone decides what
//! the storefront may see for the current tenant, channel and locale.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use rustok_api::{PortContext, PortError};
use rustok_pricing_ports::{
    MAX_PRICE_RESOLUTION_VARIANTS, PriceResolutionContext, PricingReadPort,
    ResolveProductPricesRequest, ResolvedProductPricesSnapshot,
};
use rustok_product_ports::{
    ProductCatalogReadPort, ProductStatus, StorefrontProductListImage, StorefrontProductListPrice,
    StorefrontProductProjectionRequest, StorefrontProductProjectionSubject, dto::ProductResponse,
};
use sea_orm::{DatabaseConnection, FromQueryResult, Statement};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::dto::RelationType;

const MAX_CANDIDATES: u32 = 12;
const MAX_CARDS: usize = 8;
const MAX_PARALLEL: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct RelatedProduct {
    pub id: Uuid,
    pub title: String,
    pub handle: String,
    pub image: Option<StorefrontProductListImage>,
    pub price_from: Option<StorefrontProductListPrice>,
    // Verified, sellable SKU identities; not exposed in public card payloads.
    eligible_variants: Vec<Uuid>,
}

#[derive(Debug, Default)]
pub struct ProductRecommendations {
    pub related: Vec<RelatedProduct>,
    pub accessories: Vec<RelatedProduct>,
}

fn timeout_error() -> PortError {
    PortError::timeout(
        "product_relations.read_timeout",
        "Related products are temporarily unavailable",
    )
}

fn identity_matches(product: &ProductResponse, tenant_id: Uuid, id: Uuid) -> bool {
    product.id == id
        && product.tenant_id == tenant_id
        && product.status == ProductStatus::Active
        && product.published_at.is_some()
}

fn to_card(product: ProductResponse) -> Option<RelatedProduct> {
    // The Product owner already applied site locale admission and its copy fallback.
    let translation = product.translations.into_iter().next()?;
    if translation.title.trim().is_empty() || translation.handle.trim().is_empty() {
        return None;
    }
    let image = product
        .images
        .into_iter()
        .min_by_key(|image| (image.position, image.id))
        .map(|image| StorefrontProductListImage {
            media_id: image.media_id,
            url: image.url,
            alt_text: image.alt_text,
            position: image.position,
        });
    let eligible_variants = product
        .variants
        .into_iter()
        .filter(|variant| variant.product_id == product.id && variant.in_stock)
        .map(|variant| variant.id)
        .collect();
    Some(RelatedProduct {
        id: product.id,
        title: translation.title,
        handle: translation.handle,
        image,
        price_from: None,
        eligible_variants,
    })
}

async fn read_published(
    catalog: &dyn ProductCatalogReadPort,
    context: &PortContext,
    deadline: Instant,
    tenant_id: Uuid,
    product_id: Uuid,
    fallback_locale: &str,
) -> Result<Option<ProductResponse>, PortError> {
    let owner_context = context
        .clone()
        .with_deadline(deadline.saturating_duration_since(Instant::now()));
    let result = catalog
        .read_storefront_product_projection(
            owner_context,
            StorefrontProductProjectionRequest {
                subject: StorefrontProductProjectionSubject::ProductId { product_id },
                locale: Some(context.locale.clone()),
                fallback_locale: Some(fallback_locale.to_owned()),
                public_channel_slug: context.channel.clone(),
            },
        )
        .await?;
    if result
        .as_ref()
        .is_some_and(|p| !identity_matches(p, tenant_id, product_id))
    {
        return Err(PortError::invariant_violation(
            "product_relations.public_projection_mismatch",
            "Related product scope was not confirmed",
        ));
    }
    Ok(result)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct RecommendationCandidates {
    related: Vec<Uuid>,
    accessories: Vec<Uuid>,
}

#[derive(FromQueryResult)]
struct CandidateRow {
    related_product_id: Uuid,
    is_accessory: bool,
}

async fn read_candidate_groups(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    product_id: Uuid,
    include_accessories: bool,
) -> Result<RecommendationCandidates, PortError> {
    // One statement keeps both groups on the same local snapshot while each
    // branch can use the ordered lookup index and stop at its own limit.
    // The compatibility path binds NULL for the accessory type, so it matches no rows.
    let rows = CandidateRow::find_by_statement(Statement::from_sql_and_values(
        db.get_database_backend(),
        "WITH related AS (
             SELECT related_product_id, position, id FROM product_relations
             WHERE tenant_id = $1 AND product_id = $2 AND relation_type = $3
             ORDER BY position, id LIMIT $5
         ), accessories AS (
             SELECT related_product_id, position, id FROM product_relations
             WHERE tenant_id = $1 AND product_id = $2 AND relation_type = $4
             ORDER BY position, id LIMIT $5
         )
         SELECT related_product_id, FALSE AS is_accessory, position, id FROM related
         UNION ALL
         SELECT related_product_id, TRUE AS is_accessory, position, id FROM accessories
         ORDER BY is_accessory, position, id",
        [
            tenant_id.into(),
            product_id.into(),
            RelationType::Related.as_str().into(),
            include_accessories
                .then_some(RelationType::Accessory.as_str().to_owned())
                .into(),
            i64::from(MAX_CANDIDATES).into(),
        ],
    ))
    .all(db)
    .await
    .map_err(|_| {
        PortError::unavailable(
            "product_relations.read_failed",
            "Related products are temporarily unavailable",
        )
    })?;

    let mut groups = RecommendationCandidates::default();
    for row in rows {
        if row.is_accessory {
            groups.accessories.push(row.related_product_id);
        } else {
            groups.related.push(row.related_product_id);
        }
    }
    Ok(groups)
}

fn ordered_cards(ids: &[Uuid], cards: &HashMap<Uuid, RelatedProduct>) -> Vec<RelatedProduct> {
    ids.iter()
        .filter_map(|id| cards.get(id))
        .take(MAX_CARDS)
        .cloned()
        .collect()
}

/// Existing public Related-only projection; does not read accessory edges.
pub async fn read_related_products(
    db: DatabaseConnection,
    catalog: Arc<dyn ProductCatalogReadPort>,
    context: PortContext,
    product_id: Uuid,
    fallback_locale: String,
) -> Result<Vec<RelatedProduct>, PortError> {
    read_recommendations(db, catalog, context, product_id, fallback_locale, false)
        .await
        .map(|result| result.related)
}

/// Requires a storefront-admitted caller. Reads both curated groups under one
/// budget, sharing the source check and target lookups without mixing ranks.
/// Both candidate groups come from one Relations snapshot; Product admission
/// and presentation still come from the deployment-selected Product owner.
pub async fn read_product_recommendations(
    db: DatabaseConnection,
    catalog: Arc<dyn ProductCatalogReadPort>,
    context: PortContext,
    product_id: Uuid,
    fallback_locale: String,
) -> Result<ProductRecommendations, PortError> {
    read_recommendations(db, catalog, context, product_id, fallback_locale, true).await
}

async fn read_recommendations(
    db: DatabaseConnection,
    catalog: Arc<dyn ProductCatalogReadPort>,
    context: PortContext,
    product_id: Uuid,
    fallback_locale: String,
    include_accessories: bool,
) -> Result<ProductRecommendations, PortError> {
    let tenant_id = Uuid::parse_str(&context.tenant_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            PortError::forbidden(
                "product_relations.tenant_invalid",
                "Related products are unavailable",
            )
        })?;
    if product_id.is_nil() {
        return Err(PortError::validation(
            "product_relations.product_invalid",
            "Invalid product identifier",
        ));
    }
    let budget = context
        .deadline_ms
        .map(Duration::from_millis)
        .unwrap_or(TIMEOUT)
        .min(TIMEOUT);
    let deadline = Instant::now() + budget;
    timeout_at(deadline, async {
        let RecommendationCandidates {
            related,
            accessories,
        } = read_candidate_groups(&db, tenant_id, product_id, include_accessories).await?;
        if (related.is_empty() && accessories.is_empty())
            || read_published(
                catalog.as_ref(),
                &context,
                deadline,
                tenant_id,
                product_id,
                &fallback_locale,
            )
            .await?
            .is_none()
        {
            return Ok(ProductRecommendations::default());
        }

        let mut seen = HashSet::new();
        let mut targets = related
            .iter()
            .chain(&accessories)
            .copied()
            .filter(|id| !id.is_nil() && *id != product_id && seen.insert(*id));
        let mut reads = JoinSet::new();
        let mut cards = HashMap::new();
        loop {
            while reads.len() < MAX_PARALLEL {
                let Some(id) = targets.next() else {
                    break;
                };
                let catalog = catalog.clone();
                let context = context.clone();
                let fallback_locale = fallback_locale.clone();
                reads.spawn(async move {
                    let product = read_published(
                        catalog.as_ref(),
                        &context,
                        deadline,
                        tenant_id,
                        id,
                        &fallback_locale,
                    )
                    .await?;
                    Ok::<_, PortError>(product.and_then(to_card))
                });
            }
            let Some(result) = reads.join_next().await else {
                break;
            };
            let card = result.map_err(|_| {
                PortError::unavailable(
                    "product_relations.read_interrupted",
                    "Related products are temporarily unavailable",
                )
            })??;
            if let Some(card) = card {
                cards.insert(card.id, card);
            }
        }
        Ok(ProductRecommendations {
            related: ordered_cards(&related, &cards),
            accessories: ordered_cards(&accessories, &cards),
        })
    })
    .await
    .map_err(|_| timeout_error())?
}

/// Price a bounded set of already admitted cards at one unit, using Pricing's
/// normal effective resolver. A card receives a minimum only when every one
/// of its sellable SKUs has an effective price. This is an observation, never
/// a quote promise or a fallback to compatibility/base rows.
pub async fn attach_effective_recommendation_prices(
    recommendations: &mut ProductRecommendations,
    pricing: &dyn PricingReadPort,
    context: PortContext,
    currency_code: String,
    channel_id: Uuid,
) -> Result<(), PortError> {
    for card in recommendations
        .related
        .iter_mut()
        .chain(&mut recommendations.accessories)
    {
        card.price_from = None;
    }
    let Some(channel_slug) = context
        .channel
        .as_deref()
        .filter(|slug| !slug.trim().is_empty())
    else {
        return Ok(());
    };
    if channel_id.is_nil() {
        return Ok(());
    }
    // Normalize the exact comparison scope with the platform's canonical
    // money utility. The selected Pricing owner independently validates and
    // resolves it; recommendations neither author nor calculate prices.
    let invalid_scope = || {
        PortError::validation(
            "product_relations.recommendation_price_scope_invalid",
            "Invalid recommendation price scope",
        )
    };
    let currency_code =
        rustok_core::money::normalize_currency_code(&currency_code).map_err(|_| invalid_scope())?;
    rustok_core::money::currency_exponent(&currency_code).map_err(|_| invalid_scope())?;
    let request_scope = PriceResolutionContext {
        currency_code,
        channel_id: Some(channel_id),
        channel_slug: Some(channel_slug.trim().to_ascii_lowercase()),
        region_id: None,
        price_list_id: None,
        quantity: Some(1),
    };

    let elapsed_budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
    // Leave time for the optional recommendation projection to return, even on a pricing timeout.
    let budget = elapsed_budget
        .saturating_sub(Duration::from_millis(40))
        .min(Duration::from_millis(500));
    if budget.is_zero() {
        return Ok(());
    }

    let mut seen_products = HashSet::new();
    let mut expected = BTreeMap::new();
    for card in recommendations
        .accessories
        .iter()
        .chain(&recommendations.related)
    {
        if !seen_products.insert(card.id) || card.eligible_variants.is_empty() {
            continue;
        }
        // Never present a minimum for a partial set of a Product's sellable SKUs.
        if expected.len() + card.eligible_variants.len() > MAX_PRICE_RESOLUTION_VARIANTS {
            continue;
        }
        for &sku in &card.eligible_variants {
            if sku.is_nil() || expected.insert(sku, card.id).is_some() {
                return Err(inconsistent_recommendation_prices());
            }
        }
    }
    if expected.is_empty() {
        return Ok(());
    }
    let snapshot = tokio::time::timeout(
        budget,
        pricing.resolve_product_prices(
            context.with_deadline(budget),
            ResolveProductPricesRequest {
                product_id: None,
                variant_ids: expected.keys().copied().collect(),
                pricing: request_scope.clone(),
            },
        ),
    )
    .await
    .map_err(|_| timeout_error())??;
    let minima = recommendation_price_minima(snapshot, &request_scope, expected)?;
    for card in recommendations
        .related
        .iter_mut()
        .chain(&mut recommendations.accessories)
    {
        card.price_from = minima.get(&card.id).cloned();
    }
    Ok(())
}

fn inconsistent_recommendation_prices() -> PortError {
    PortError::invariant_violation(
        "product_relations.recommendation_price_mismatch",
        "Recommendation prices were not confirmed",
    )
}

fn recommendation_price_minima(
    snapshot: ResolvedProductPricesSnapshot,
    request_scope: &PriceResolutionContext,
    mut expected: BTreeMap<Uuid, Uuid>,
) -> Result<HashMap<Uuid, StorefrontProductListPrice>, PortError> {
    if snapshot.context != *request_scope || snapshot.items.len() != expected.len() {
        return Err(inconsistent_recommendation_prices());
    }
    let mut best = HashMap::<Uuid, (Uuid, StorefrontProductListPrice)>::new();
    let mut unpriced_products = HashSet::new();
    for item in snapshot.items {
        if expected.remove(&item.variant_id) != Some(item.product_id) {
            return Err(inconsistent_recommendation_prices());
        }
        let Some(price) = item.price else {
            unpriced_products.insert(item.product_id);
            continue;
        };
        if price.currency_code != request_scope.currency_code || price.amount.is_sign_negative() {
            return Err(inconsistent_recommendation_prices());
        }
        let compare_at_amount = price
            .compare_at_amount
            .filter(|amount| price.on_sale && *amount > price.amount);
        let entry = StorefrontProductListPrice {
            currency_code: price.currency_code,
            amount: price.amount,
            compare_at_amount,
            on_sale: compare_at_amount.is_some(),
        };
        let rank = (entry.amount, item.variant_id);
        if best
            .get(&item.product_id)
            .is_none_or(|(sku, current)| rank < (current.amount, *sku))
        {
            best.insert(item.product_id, (item.variant_id, entry));
        }
    }
    best.retain(|product_id, _| !unpriced_products.contains(product_id));
    Ok(best
        .into_iter()
        .map(|(id, (_, price))| (id, price))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::ConnectionTrait;

    #[tokio::test]
    async fn sqlite_candidate_groups_apply_independent_limits_and_scope() {
        use sea_orm::{Database, DbBackend};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE product_relations (
                id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, product_id TEXT NOT NULL,
                related_product_id TEXT NOT NULL, relation_type TEXT NOT NULL, position INT NOT NULL
            )",
        )
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        let product_id = Uuid::new_v4();
        for (relation_type, offset) in [("related", 100), ("accessory", 200), ("alternative", 300)]
        {
            for i in (0..15).rev() {
                let target = Uuid::from_u128(offset + i as u128);
                db.execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "INSERT INTO product_relations VALUES ($1, $2, $3, $4, $5, $6)",
                    [
                        Uuid::new_v4().into(),
                        tenant_id.into(),
                        product_id.into(),
                        target.into(),
                        relation_type.into(),
                        i.into(),
                    ],
                ))
                .await
                .unwrap();
            }
        }
        for (tenant, product) in [(Uuid::new_v4(), product_id), (tenant_id, Uuid::new_v4())] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO product_relations VALUES ($1, $2, $3, $4, 'related', 0)",
                [
                    Uuid::new_v4().into(),
                    tenant.into(),
                    product.into(),
                    Uuid::new_v4().into(),
                ],
            ))
            .await
            .unwrap();
        }

        let groups = read_candidate_groups(&db, tenant_id, product_id, true)
            .await
            .unwrap();
        let expected = |offset| {
            (0..u128::from(MAX_CANDIDATES))
                .map(|i| Uuid::from_u128(offset + i))
                .collect::<Vec<_>>()
        };
        assert_eq!(groups.related, expected(100));
        assert_eq!(groups.accessories, expected(200));

        let related_only = read_candidate_groups(&db, tenant_id, product_id, false)
            .await
            .unwrap();
        assert_eq!(related_only.related, groups.related);
        assert!(related_only.accessories.is_empty());
    }

    #[tokio::test]
    #[ignore = "requires a disposable PostgreSQL database"]
    async fn postgres_candidate_groups_share_one_statement_snapshot() {
        use sea_orm::{ConnectOptions, Database, DbBackend, TransactionTrait};

        let url =
            std::env::var("RUSTOK_RELATIONS_TEST_POSTGRES_URL").expect("disposable PostgreSQL URL");
        let admin = Database::connect(&url).await.unwrap();
        let schema = format!("relation_snapshot_{}", Uuid::new_v4().simple());
        admin
            .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let mut options = ConnectOptions::new(url);
        options.set_schema_search_path(&schema).max_connections(4);
        let db = Database::connect(options).await.unwrap();

        // Pause inside the Related projection after its SQL snapshot is taken.
        // The helper exists only in this test schema and is never part of storage.
        db.execute_unprepared(
            "CREATE TABLE relation_fixture (
                id UUID PRIMARY KEY, tenant_id UUID NOT NULL, product_id UUID NOT NULL,
                related_product_id UUID NOT NULL, relation_type TEXT NOT NULL, position INT NOT NULL
            );
            CREATE FUNCTION wait_for_fixture_writer(target UUID) RETURNS UUID
                LANGUAGE plpgsql VOLATILE AS $$
                BEGIN
                    PERFORM pg_advisory_xact_lock(527412191);
                    RETURN target;
                END;
                $$;
            CREATE VIEW product_relations AS
                SELECT id, tenant_id, product_id, relation_type, position,
                       CASE WHEN relation_type = 'related'
                            THEN wait_for_fixture_writer(related_product_id)
                            ELSE related_product_id END AS related_product_id
                FROM relation_fixture;",
        )
        .await
        .unwrap();

        let tenant_id = Uuid::new_v4();
        let product_id = Uuid::new_v4();
        let old_related = Uuid::new_v4();
        let old_accessory = Uuid::new_v4();
        let new_related = Uuid::new_v4();
        let new_accessory = Uuid::new_v4();
        for (kind, target) in [("related", old_related), ("accessory", old_accessory)] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO relation_fixture VALUES ($1, $2, $3, $4, $5, 0)",
                [
                    Uuid::new_v4().into(),
                    tenant_id.into(),
                    product_id.into(),
                    target.into(),
                    kind.into(),
                ],
            ))
            .await
            .unwrap();
        }

        let writer = db.begin().await.unwrap();
        writer
            .execute_unprepared("SELECT pg_advisory_xact_lock(527412191)")
            .await
            .unwrap();
        writer
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE relation_fixture
             SET related_product_id = CASE WHEN relation_type = 'related' THEN $1 ELSE $2 END",
                [new_related.into(), new_accessory.into()],
            ))
            .await
            .unwrap();

        let reader = tokio::spawn({
            let db = db.clone();
            async move {
                read_candidate_groups(&db, tenant_id, product_id, true)
                    .await
                    .unwrap()
            }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let row = db
                    .query_one_raw(Statement::from_string(
                        DbBackend::Postgres,
                        "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory'
                        AND classid = 0 AND objid = 527412191 AND NOT granted) AS waiting",
                    ))
                    .await
                    .unwrap()
                    .unwrap();
                if row.try_get::<bool>("", "waiting").unwrap() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("reader reached the Related query inside its statement snapshot");

        writer.commit().await.unwrap();
        let original = reader.await.unwrap();
        let current = read_candidate_groups(&db, tenant_id, product_id, true)
            .await
            .unwrap();
        db.close().await.unwrap();
        admin
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();

        assert_eq!(
            original,
            RecommendationCandidates {
                related: vec![old_related],
                accessories: vec![old_accessory],
            }
        );
        assert_eq!(
            current,
            RecommendationCandidates {
                related: vec![new_related],
                accessories: vec![new_accessory],
            }
        );
    }

    fn projection(tenant_id: Uuid, product_id: Uuid) -> ProductResponse {
        serde_json::from_value(serde_json::json!({
            "id": product_id,
            "tenant_id": tenant_id,
            "status": "active",
            "fulfillment_requirement": "physical",
            "tags": [],
            "metadata": {"admin_note": "never public"},
            "created_at": "2026-12-14T00:00:00Z",
            "updated_at": "2026-12-14T00:00:00Z",
            "published_at": "2026-12-14T00:00:00Z",
            "revision": 1,
            "translations": [
                {"locale":"en", "title":"Trail shoe", "handle":"trail-shoe"}
            ],
            "variants": [],
            "images": [
                {"id":Uuid::from_u128(3),"media_id":Uuid::from_u128(4),"url":"/secondary","position":1},
                {"id":Uuid::from_u128(1),"media_id":Uuid::from_u128(2),"url":"/cover","position":0}
            ]
        })).expect("public Product snapshot")
    }

    #[test]
    fn rejects_owner_projection_outside_the_public_product_identity() {
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        let mut product = projection(tenant, id);
        assert!(identity_matches(&product, tenant, id));
        assert!(!identity_matches(&product, Uuid::new_v4(), id));
        assert!(!identity_matches(&product, tenant, Uuid::new_v4()));
        product.published_at = None;
        assert!(!identity_matches(&product, tenant, id));
    }

    #[test]
    fn card_uses_owner_copy_and_gallery_cover() {
        let tenant = Uuid::new_v4();
        let id = Uuid::new_v4();
        let card = to_card(projection(tenant, id)).expect("complete public copy");
        assert_eq!(card.id, id);
        assert_eq!(card.title, "Trail shoe");
        assert_eq!(card.handle, "trail-shoe");
        assert_eq!(card.image.unwrap().url, "/cover");
    }
    #[test]
    fn accessories_and_related_keep_their_own_order() {
        let tenant = Uuid::new_v4();
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let third = Uuid::from_u128(3);
        let unavailable = Uuid::from_u128(9);
        let cards = [first, second, third]
            .into_iter()
            .map(|id| (id, to_card(projection(tenant, id)).unwrap()))
            .collect();
        let related = ordered_cards(&[first, unavailable, second], &cards);
        let accessories = ordered_cards(&[third, second], &cards);
        assert_eq!(
            related.iter().map(|card| card.id).collect::<Vec<_>>(),
            vec![first, second]
        );
        assert_eq!(
            accessories.iter().map(|card| card.id).collect::<Vec<_>>(),
            vec![third, second]
        );
    }

    #[test]
    fn price_from_uses_the_cheapest_verified_quote_and_its_own_compare_at() {
        use rustok_pricing_ports::{
            PriceResolutionSource, ProductPriceResolutionSnapshot, ResolvedPrice,
        };

        let product = Uuid::from_u128(1);
        let first_sku = Uuid::from_u128(2);
        let second_sku = Uuid::from_u128(3);
        let unpriced_product = Uuid::from_u128(4);
        let unpriced_sku = Uuid::from_u128(5);
        let scope = PriceResolutionContext {
            currency_code: "EUR".into(),
            channel_id: Some(Uuid::from_u128(6)),
            channel_slug: Some("storefront".into()),
            quantity: Some(1),
            region_id: None,
            price_list_id: None,
        };
        let effective = |variant_id, amount: &str, compare: &str| ProductPriceResolutionSnapshot {
            product_id: product,
            variant_id,
            price: Some(ResolvedPrice {
                source: PriceResolutionSource::PriceListOverride {
                    price_id: Uuid::from_u128(7),
                    price_list_id: Uuid::from_u128(8),
                },
                currency_code: "EUR".into(),
                amount: amount.parse().unwrap(),
                compare_at_amount: Some(compare.parse().unwrap()),
                discount_percent: None,
                on_sale: true,
                region_id: None,
                min_quantity: None,
                max_quantity: None,
                price_list_id: Some(Uuid::from_u128(8)),
                channel_id: scope.channel_id,
                channel_slug: scope.channel_slug.clone(),
            }),
        };
        let expected = BTreeMap::from([
            (first_sku, product),
            (second_sku, product),
            (unpriced_sku, unpriced_product),
        ]);
        let snapshot = ResolvedProductPricesSnapshot {
            context: scope.clone(),
            resolved_at: chrono::Utc::now(),
            items: vec![
                effective(first_sku, "8.99", "20.00"),
                effective(second_sku, "5.99", "6.99"),
                ProductPriceResolutionSnapshot {
                    product_id: unpriced_product,
                    variant_id: unpriced_sku,
                    price: None,
                },
            ],
        };
        let minima =
            recommendation_price_minima(snapshot.clone(), &scope, expected.clone()).unwrap();
        assert_eq!(minima.len(), 1);
        let price = &minima[&product];
        assert_eq!(price.amount.to_string(), "5.99");
        assert_eq!(price.compare_at_amount.unwrap().to_string(), "6.99");

        // A complete response can still lack an effective price for one of a
        // Product's sellable SKUs. The other SKU must not become its minimum.
        let mut missing_price = snapshot.clone();
        missing_price.items[1].price = None;
        missing_price.items[2] = ProductPriceResolutionSnapshot {
            product_id: unpriced_product,
            ..effective(unpriced_sku, "3.00", "4.00")
        };
        let mut reversed = missing_price.clone();
        reversed.items.reverse();
        for response in [missing_price, reversed] {
            let minima = recommendation_price_minima(response, &scope, expected.clone()).unwrap();
            assert!(!minima.contains_key(&product));
            assert_eq!(minima[&unpriced_product].amount.to_string(), "3.00");
        }

        let mut mismatched = snapshot.clone();
        mismatched.items[0].price.as_mut().unwrap().currency_code = "USD".into();
        assert!(recommendation_price_minima(mismatched, &scope, expected.clone()).is_err());
        let mut partial = snapshot;
        partial.items.pop();
        assert!(recommendation_price_minima(partial, &scope, expected).is_err());
    }
}
