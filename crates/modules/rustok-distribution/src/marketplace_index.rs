//! Explicit Marketplace publication and verified shadow reads on separate PostgreSQL databases.
use std::{collections::BTreeMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_index::{
    DomainError, EntityKey, EntityName, FieldCardinality, FieldName, IndexField, IndexMutation,
    IndexRecord, IndexSchema, IndexValue, IndexValueType, LocaleMode, ModuleName,
    MutationApplyOutcome, MutationDelivery, PostgresMutationStore, SchemaRef, SchemaRegistry,
    SchemaVersion, lock_index_storage_identity,
};
use rustok_marketplace_listing_ports::{
    BuyerOfferObservation, BuyerOfferScope, BuyerSellerMatchRequest, BuyerSellerOfferMatch,
    MarketplaceBuyerOfferSourcePort, MarketplaceBuyerSellerMatchPort,
    validate_buyer_offer_candidates, validate_buyer_offer_publication,
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr, Statement,
    TransactionTrait,
};
use thiserror::Error;
use uuid::Uuid;

pub type NativeMarketplaceBuyerOfferSourcePort =
    dyn MarketplaceBuyerOfferSourcePort<DatabaseTransaction>;

const DELIVERY_NAMESPACE: Uuid = Uuid::from_u128(0xb4cf1e9c52034c27ad269dabdae880ff);

#[derive(Debug, Clone)]
pub struct BuyerOfferPublish {
    pub context: PortContext,
    pub scope: BuyerOfferScope,
    pub index_storage_id: Uuid,
}

#[derive(Debug, Error)]
pub enum BuyerOfferPublishError {
    #[error("Marketplace publication requires a bounded PostgreSQL request")]
    Invalid,
    #[error("Marketplace publication reached its deadline; retry the same scope")]
    Deadline,
    #[error("Marketplace owner state could not be verified")]
    Owner(#[from] PortError),
    #[error("Marketplace publication storage is unavailable")]
    Database(#[from] DbErr),
    #[error("Marketplace Index write could not be verified")]
    Index,
}

pub fn buyer_offer_index_schema() -> Result<IndexSchema, DomainError> {
    let field = |name, value_type| -> Result<IndexField, DomainError> {
        Ok(IndexField {
            name: FieldName::new(name)?,
            value_type,
            cardinality: FieldCardinality::One,
            nullable: false,
            selectable: true,
            filterable: true,
            sortable: false,
        })
    };
    Ok(IndexSchema {
        reference: SchemaRef {
            module: ModuleName::new("rustok-marketplace-listing")?,
            entity: EntityName::new("buyer-offer")?,
            version: SchemaVersion::INITIAL,
        },
        locale_mode: LocaleMode::None,
        fields: vec![
            field("seller_id", IndexValueType::Uuid)?,
            field("product_id", IndexValueType::Uuid)?,
            field("variant_id", IndexValueType::Uuid)?,
            field("market_slug", IndexValueType::String)?,
            field("channel_slug", IndexValueType::String)?,
            field("terms_version", IndexValueType::Integer)?,
        ],
        links: vec![],
    })
}

/// Publish exact retained Listing identities against one Seller/market/channel.
/// All writes land in one Index transaction while the owner facts are locked.
/// This operation neither acknowledges Events nor enables buyer queries.
pub async fn publish_buyer_offers_to_separate_store(
    owner: &DatabaseConnection,
    index: &DatabaseConnection,
    listing_source: Option<&NativeMarketplaceBuyerOfferSourcePort>,
    request: BuyerOfferPublish,
) -> Result<Vec<MutationApplyOutcome>, BuyerOfferPublishError> {
    use BuyerOfferPublishError as E;
    let listing_source = listing_source.ok_or_else(listing_source_unavailable)?;
    let budget = request
        .context
        .deadline_ms
        .filter(|ms| (1..=30_000).contains(ms))
        .ok_or(E::Invalid)?;
    let tenant = request
        .context
        .tenant_id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or(E::Invalid)?;
    let channel = request.context.channel.as_deref().ok_or(E::Invalid)?;
    if owner.get_database_backend() != DbBackend::Postgres
        || index.get_database_backend() != DbBackend::Postgres
        || request.index_storage_id.is_nil()
    {
        return Err(E::Invalid);
    }

    tokio::time::timeout(Duration::from_millis(budget), async {
        let source = owner.begin().await?;
        source
            .execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .await?;
        cap_statement_timeout(&source, budget as i64).await?;
        let observations = listing_source
            .lock_buyer_offers(&source, &request.context, &request.scope)
            .await?;
        validate_buyer_offer_publication(&request.context, &request.scope, &observations)?;
        let schema = buyer_offer_index_schema().map_err(|_| E::Index)?;
        let mut registry = SchemaRegistry::new();
        registry
            .register_batch([schema.clone()])
            .map_err(|_| E::Index)?;
        let deliveries = observations
            .into_iter()
            .map(|row| {
                offer_delivery(
                    tenant,
                    &schema,
                    request.scope.seller_id,
                    &request.scope.market_slug,
                    channel,
                    row,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;

        let target = index.begin().await?;
        cap_statement_timeout(&target, budget as i64).await?;
        lock_index_storage_identity(&target, request.index_storage_id)
            .await
            .map_err(|_| E::Index)?;
        let outcomes = PostgresMutationStore::new(index.clone())
            .apply_projection_batch_in_transaction(
                &target,
                &registry,
                tenant,
                &schema.reference,
                &deliveries,
            )
            .await
            .map_err(|_| E::Index)?;
        if !PostgresMutationStore::lock_current_deliveries_in_transaction(
            &target,
            &registry,
            &deliveries,
        )
        .await
        .map_err(|_| E::Index)?
        {
            return Err(E::Index);
        }
        // Do not commit if the session holding the owner locks has expired.
        source.execute_unprepared("SELECT 1").await?;
        target.commit().await?;
        source.rollback().await?;
        Ok(outcomes)
    })
    .await
    .map_err(|_| E::Deadline)?
}

/// Explicit shadow implementation of the existing buyer seller-match port.
/// Requires a complete Product-admitted candidate set before sorting, paging
/// or counting. Not registered by runtime defaults; no fallback or publication.
pub struct SeparateIndexBuyerSellerMatcher {
    owner: DatabaseConnection,
    index: DatabaseConnection,
    index_storage_id: Uuid,
    listing_source: Option<Arc<NativeMarketplaceBuyerOfferSourcePort>>,
}

impl SeparateIndexBuyerSellerMatcher {
    pub fn new(
        owner: DatabaseConnection,
        index: DatabaseConnection,
        index_storage_id: Uuid,
        listing_source: Option<Arc<NativeMarketplaceBuyerOfferSourcePort>>,
    ) -> Self {
        Self {
            owner,
            index,
            index_storage_id,
            listing_source,
        }
    }
}

#[async_trait]
impl MarketplaceBuyerSellerMatchPort for SeparateIndexBuyerSellerMatcher {
    async fn match_buyer_seller_offers(
        &self,
        context: PortContext,
        request: BuyerSellerMatchRequest,
    ) -> Result<Vec<BuyerSellerOfferMatch>, PortError> {
        let listing_source = self
            .listing_source
            .as_deref()
            .ok_or_else(listing_source_unavailable)?;
        let invalid = || {
            PortError::validation(
                "marketplace_listing.buyer_offer_index_scope_invalid",
                "A selected PostgreSQL owner, Index and bounded deadline are required",
            )
        };
        let budget = context
            .deadline_ms
            .filter(|ms| (1..=30_000).contains(ms))
            .ok_or_else(invalid)?;
        let tenant = context
            .tenant_id
            .parse::<Uuid>()
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(invalid)?;
        if self.owner.get_database_backend() != DbBackend::Postgres
            || self.index.get_database_backend() != DbBackend::Postgres
            || self.index_storage_id.is_nil()
        {
            return Err(invalid());
        }
        let timeout = || {
            PortError::timeout(
                "marketplace_listing.buyer_offer_index_timeout",
                "The selected offer verification deadline elapsed",
            )
        };
        let deadline = tokio::time::Instant::now() + Duration::from_millis(budget);
        let result = tokio::time::timeout_at(deadline, async {
            let source = self
                .owner
                .begin()
                .await
                .map_err(|_| unreadable_offer_index())?;
            source
                .execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                .await
                .map_err(|_| unreadable_offer_index())?;
            cap_statement_timeout(&source, budget as i64)
                .await
                .map_err(|_| unreadable_offer_index())?;
            let observations = listing_source
                .lock_buyer_offer_candidates(&source, &context, &request)
                .await?;
            validate_buyer_offer_candidates(&context, &request, &observations)?;
            let target = self
                .index
                .begin()
                .await
                .map_err(|_| unreadable_offer_index())?;
            cap_statement_timeout(&target, budget as i64)
                .await
                .map_err(|_| unreadable_offer_index())?;
            lock_index_storage_identity(&target, self.index_storage_id)
                .await
                .map_err(|_| unreadable_offer_index())?;

            let (registry, deliveries) = buyer_offer_deliveries(tenant, &request, &observations)?;
            if !deliveries.is_empty()
                && !PostgresMutationStore::lock_current_deliveries_in_transaction(
                    &target,
                    &registry,
                    &deliveries,
                )
                .await
                .map_err(|_| unreadable_offer_index())?
            {
                return Err(unreadable_offer_index());
            }
            source
                .execute_unprepared("SELECT 1")
                .await
                .map_err(|_| unreadable_offer_index())?;
            let matches = matches_from_observations(&request, observations);
            target
                .rollback()
                .await
                .map_err(|_| unreadable_offer_index())?;
            source
                .rollback()
                .await
                .map_err(|_| unreadable_offer_index())?;
            Ok(matches)
        })
        .await
        .map_err(|_| timeout())?;
        if tokio::time::Instant::now() >= deadline {
            return Err(timeout());
        }
        result
    }
}

#[cfg(all(feature = "mod-pricing", feature = "mod-inventory"))]
pub(crate) async fn verify_buyer_offers_in_index_snapshot(
    owner: &DatabaseTransaction,
    index: &DatabaseTransaction,
    expected_storage: Uuid,
    listing_source: Option<&NativeMarketplaceBuyerOfferSourcePort>,
    context: &PortContext,
    request: &BuyerSellerMatchRequest,
) -> Result<Vec<BuyerSellerOfferMatch>, PortError> {
    let listing_source = listing_source.ok_or_else(listing_source_unavailable)?;
    let observations = listing_source
        .lock_buyer_offer_candidates(owner, context, request)
        .await?;
    validate_buyer_offer_candidates(context, request, &observations)?;
    let tenant = context
        .tenant_id
        .parse()
        .map_err(|_| unreadable_offer_index())?;
    rustok_index::verify_index_storage_identity_in_snapshot(index, expected_storage)
        .await
        .map_err(|_| unreadable_offer_index())?;
    let (registry, deliveries) = buyer_offer_deliveries(tenant, request, &observations)?;
    if !deliveries.is_empty()
        && !PostgresMutationStore::verify_current_deliveries_in_snapshot(
            index,
            &registry,
            &deliveries,
        )
        .await
        .map_err(|_| unreadable_offer_index())?
    {
        return Err(unreadable_offer_index());
    }
    Ok(matches_from_observations(request, observations))
}

fn buyer_offer_deliveries(
    tenant: Uuid,
    request: &BuyerSellerMatchRequest,
    observations: &[BuyerOfferObservation],
) -> Result<(SchemaRegistry, Vec<MutationDelivery>), PortError> {
    let mut registry = SchemaRegistry::new();
    let schema = buyer_offer_index_schema().map_err(|_| unreadable_offer_index())?;
    registry
        .register_batch([schema.clone()])
        .map_err(|_| unreadable_offer_index())?;
    let deliveries = observations
        .iter()
        .map(|row| {
            offer_delivery(
                tenant,
                &schema,
                request.seller_id,
                &request.market_slug,
                &request.channel_slug,
                row.clone(),
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| unreadable_offer_index())?;
    Ok((registry, deliveries))
}

fn matches_from_observations(
    request: &BuyerSellerMatchRequest,
    observations: Vec<BuyerOfferObservation>,
) -> Vec<BuyerSellerOfferMatch> {
    let mut by_variant = observations
        .into_iter()
        .map(|row| (row.variant_id, row))
        .collect::<BTreeMap<_, _>>();
    request
        .candidates
        .iter()
        .copied()
        .filter_map(|candidate| {
            let row = by_variant.remove(&candidate.variant_id)?;
            Some(BuyerSellerOfferMatch {
                listing_id: row.listing_id,
                seller_id: request.seller_id,
                candidate,
                terms_version: row.eligible_terms_version?,
            })
        })
        .collect()
}

fn unreadable_offer_index() -> PortError {
    PortError::unavailable(
        "marketplace_listing.buyer_offer_index_unverified",
        "The configured Index could not verify the current offer batch",
    )
}

fn offer_delivery(
    tenant_id: Uuid,
    schema: &IndexSchema,
    seller_id: Uuid,
    market: &str,
    channel: &str,
    observation: BuyerOfferObservation,
) -> Result<MutationDelivery, BuyerOfferPublishError> {
    use BuyerOfferPublishError as E;
    let BuyerOfferObservation {
        listing_id,
        product_id,
        variant_id,
        source_version,
        eligible_terms_version,
        ..
    } = observation;
    let key = EntityKey {
        tenant_id,
        schema: schema.reference.clone(),
        entity_id: listing_id,
        locale: None,
    };
    let mut seed = [0; 40];
    seed[..16].copy_from_slice(tenant_id.as_bytes());
    seed[16..32].copy_from_slice(listing_id.as_bytes());
    seed[32..].copy_from_slice(&source_version.to_be_bytes());
    let event_id = Uuid::new_v5(&DELIVERY_NAMESPACE, &seed);
    let mutation = if let Some(terms_version) = eligible_terms_version {
        let fields = [
            ("seller_id", IndexValue::Uuid(seller_id)),
            ("product_id", IndexValue::Uuid(product_id)),
            ("variant_id", IndexValue::Uuid(variant_id)),
            ("market_slug", IndexValue::String(market.to_owned())),
            ("channel_slug", IndexValue::String(channel.to_owned())),
            (
                "terms_version",
                IndexValue::Integer(i64::from(terms_version)),
            ),
        ]
        .into_iter()
        .map(|(name, value)| FieldName::new(name).map(|name| (name, value)))
        .collect::<Result<BTreeMap<_, _>, _>>()
        .map_err(|_| E::Index)?;
        IndexMutation::Upsert {
            event_id,
            record: IndexRecord {
                key,
                source_version,
                fields,
                links: vec![],
            },
        }
    } else {
        IndexMutation::Delete {
            event_id,
            key,
            source_version,
        }
    };
    MutationDelivery::from_event("marketplace-buyer-offer", mutation).map_err(|_| E::Index)
}

async fn cap_statement_timeout(
    transaction: &DatabaseTransaction,
    budget: i64,
) -> Result<(), DbErr> {
    transaction
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT set_config('statement_timeout',
            LEAST(COALESCE(NULLIF(setting::bigint, 0), $1::bigint), $1::bigint)::text,
            true) FROM pg_settings WHERE name = 'statement_timeout'",
            [budget.into()],
        ))
        .await?;
    Ok(())
}

fn listing_source_unavailable() -> PortError {
    PortError::unavailable(
        "marketplace_listing.listing_source_capability_unavailable",
        "Selected Listing transaction authority is unavailable",
    )
}
