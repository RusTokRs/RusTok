//! Locked, bounded Listing-owned buyer eligibility facts for shadow publication.
use std::collections::{BTreeMap, BTreeSet};

use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_marketplace_seller_ports::{
    MarketplaceSellerBuyerRevisionPort, MarketplaceSellerStatus, validate_buyer_seller_revision,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use uuid::Uuid;

use crate::{
    BUYER_SELLER_MATCH_CLAIM, BuyerSellerMatchRequest, MAX_BUYER_SELLER_CANDIDATES,
    MarketplaceListingApprovalStatus, MarketplaceListingStatus,
    buyer_seller_match::{has_buyer_terms, valid_slug},
};

/// Native Seller participant uses the same caller-owned transaction.
pub type NativeMarketplaceSellerBuyerRevisionPort =
    dyn MarketplaceSellerBuyerRevisionPort<DatabaseTransaction>;

pub use rustok_marketplace_listing_ports::buyer::{
    BUYER_OFFER_PUBLISH_CLAIM, BuyerOfferObservation, BuyerOfferScope,
    MarketplaceBuyerOfferSourcePort,
};

pub type NativeMarketplaceBuyerOfferSourcePort =
    dyn MarketplaceBuyerOfferSourcePort<DatabaseTransaction>;

struct NativeBuyerOfferSource {
    seller_revision: std::sync::Arc<NativeMarketplaceSellerBuyerRevisionPort>,
}

/// Only a composition root may select the native Listing/Seller participant.
pub fn in_process_marketplace_buyer_offer_source_port(
    seller_revision: std::sync::Arc<NativeMarketplaceSellerBuyerRevisionPort>,
) -> std::sync::Arc<NativeMarketplaceBuyerOfferSourcePort> {
    std::sync::Arc::new(NativeBuyerOfferSource { seller_revision })
}

#[async_trait::async_trait]
impl MarketplaceBuyerOfferSourcePort<DatabaseTransaction> for NativeBuyerOfferSource {
    async fn lock_buyer_offers(
        &self,
        transaction: &DatabaseTransaction,
        context: &PortContext,
        scope: &BuyerOfferScope,
    ) -> Result<Vec<BuyerOfferObservation>, PortError> {
        lock_buyer_offers(transaction, self.seller_revision.as_ref(), context, scope).await
    }

    async fn lock_buyer_offer_candidates(
        &self,
        transaction: &DatabaseTransaction,
        context: &PortContext,
        request: &BuyerSellerMatchRequest,
    ) -> Result<Vec<BuyerOfferObservation>, PortError> {
        lock_buyer_offer_candidates(transaction, self.seller_revision.as_ref(), context, request)
            .await
    }
}

/// Source and Seller must be native to this PostgreSQL transaction. Exact
/// retained identities are required even when an offer is no longer eligible.
async fn lock_buyer_offers(
    transaction: &DatabaseTransaction,
    seller_revision: &NativeMarketplaceSellerBuyerRevisionPort,
    context: &PortContext,
    scope: &BuyerOfferScope,
) -> Result<Vec<BuyerOfferObservation>, PortError> {
    require_claim(context, BUYER_OFFER_PUBLISH_CLAIM)?;
    let tenant_id = context
        .tenant_id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(invalid_scope)?;
    let channel = context
        .channel
        .as_deref()
        .filter(|slug| valid_slug(slug))
        .ok_or_else(invalid_scope)?;
    if transaction.get_database_backend() != DbBackend::Postgres
        || scope.seller_id.is_nil()
        || !valid_slug(&scope.market_slug)
        || !(1..=MAX_BUYER_SELLER_CANDIDATES).contains(&scope.listing_ids.len())
    {
        return Err(invalid_scope());
    }
    let ids = scope.listing_ids.iter().copied().collect::<BTreeSet<_>>();
    if ids.len() != scope.listing_ids.len() || ids.contains(&Uuid::nil()) {
        return Err(invalid_scope());
    }
    let rows = lock_scope(
        transaction,
        seller_revision,
        tenant_id,
        scope.seller_id,
        &scope.market_slug,
        channel,
        &ids,
        true,
    )
    .await?;
    if rows.len() != ids.len() {
        return Err(unverified());
    }
    Ok(rows)
}

/// Read a complete Product-admitted batch in a read-write PostgreSQL
/// repeatable-read or serializable transaction (row locks, no writes).
/// A missing listing is a non-match; missing terms for a retained listing
/// are not. Inactive retained listings still require Index tombstones.
async fn lock_buyer_offer_candidates(
    transaction: &DatabaseTransaction,
    seller_revision: &NativeMarketplaceSellerBuyerRevisionPort,
    context: &PortContext,
    request: &BuyerSellerMatchRequest,
) -> Result<Vec<BuyerOfferObservation>, PortError> {
    require_claim(context, BUYER_SELLER_MATCH_CLAIM)?;
    let tenant = context
        .tenant_id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(invalid_scope)?;
    if transaction.get_database_backend() != DbBackend::Postgres
        || request.seller_id.is_nil()
        || !valid_slug(&request.market_slug)
        || !valid_slug(&request.channel_slug)
        || context.channel.as_deref() != Some(request.channel_slug.as_str())
        || request.candidates.len() > MAX_BUYER_SELLER_CANDIDATES
    {
        return Err(invalid_scope());
    }
    let candidates: BTreeMap<_, _> = request
        .candidates
        .iter()
        .map(|candidate| (candidate.variant_id, candidate.product_id))
        .collect();
    if candidates.len() != request.candidates.len()
        || candidates
            .iter()
            .any(|(variant, product)| variant.is_nil() || product.is_nil())
    {
        return Err(invalid_scope());
    }
    let snapshot = transaction
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_setting('transaction_isolation') IN ('repeatable read', 'serializable')
                    AND NOT current_setting('transaction_read_only')::boolean AS usable",
        ))
        .await
        .map_err(|_| unavailable())?
        .ok_or_else(unavailable)?;
    if !snapshot
        .try_get::<bool>("", "usable")
        .map_err(|_| unavailable())?
    {
        return Err(PortError::validation(
            "marketplace_listing.buyer_offer_snapshot_required",
            "Buyer offer verification requires a lockable repeatable owner snapshot",
        ));
    }
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let ids = candidates.keys().copied().collect();
    let rows = lock_scope(
        transaction,
        seller_revision,
        tenant,
        request.seller_id,
        &request.market_slug,
        &request.channel_slug,
        &ids,
        false,
    )
    .await?;
    let mut seen = BTreeSet::new();
    if rows.iter().any(|row| {
        candidates.get(&row.variant_id) != Some(&row.product_id) || !seen.insert(row.variant_id)
    }) {
        return Err(unverified());
    }
    Ok(rows)
}

async fn lock_scope(
    transaction: &DatabaseTransaction,
    seller_revision: &NativeMarketplaceSellerBuyerRevisionPort,
    tenant_id: Uuid,
    seller_id: Uuid,
    market: &str,
    channel: &str,
    ids: &BTreeSet<Uuid>,
    by_listing: bool,
) -> Result<Vec<BuyerOfferObservation>, PortError> {
    // Pin the resolved tables against DDL, then verify their identity even for
    // empty selections. An empty shadow table cannot establish a non-match.
    transaction.execute_unprepared(
        "LOCK TABLE marketplace_listings, marketplace_listing_terms IN ACCESS SHARE MODE NOWAIT",
    ).await.map_err(|_| unavailable())?;
    let current = transaction
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT NOT EXISTS (
            SELECT 1 FROM unnest(ARRAY['marketplace_listings','marketplace_listing_terms']) name
            LEFT JOIN pg_catalog.pg_class installed ON installed.oid = pg_catalog.to_regclass(name)
              AND installed.relnamespace = pg_catalog.to_regnamespace(pg_catalog.current_schema())
              AND installed.relkind = 'r' AND installed.relpersistence = 'p'
            WHERE installed.oid IS NULL
         ) AS current",
        ))
        .await
        .map_err(|_| unavailable())?
        .ok_or_else(unverified)?;
    if !current
        .try_get::<bool>("", "current")
        .map_err(|_| unverified())?
    {
        return Err(unverified());
    }
    let seller_proof = seller_revision
        .lock_buyer_seller_revision(transaction, tenant_id, seller_id)
        .await?;
    validate_buyer_seller_revision(tenant_id, seller_id, &seller_proof)?;
    let seller_revision = seller_proof.revision;
    let seller_status = seller_proof.status;
    let key = if by_listing {
        "id"
    } else {
        "master_variant_id"
    };
    let rows = transaction.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!("SELECT listing.id, listing.master_product_id, listing.master_variant_id,
                listing.buyer_revision, listing.status, listing.approval_status,
                listing.published_at IS NOT NULL AS published,
                terms.version, terms.pricing_reference, terms.inventory_reference
         FROM marketplace_listings listing
         LEFT JOIN LATERAL (
             SELECT version, pricing_reference, inventory_reference
             FROM marketplace_listing_terms
             WHERE tenant_id = listing.tenant_id AND listing_id = listing.id
               AND version = listing.current_terms_version
             FOR SHARE NOWAIT
         ) terms ON TRUE
         WHERE listing.tenant_id = $1 AND listing.seller_id = $2
           AND listing.market_slug = $3 AND listing.channel_slug = $4
           AND listing.{key} IN (SELECT value::uuid FROM pg_catalog.jsonb_array_elements_text($5::jsonb))
         ORDER BY listing.id LIMIT $6 FOR SHARE OF listing NOWAIT"),
        [tenant_id.into(), seller_id.into(), market.into(), channel.into(), serde_json::json!(ids).into(), (ids.len() as i64 + 1).into()],
    )).await.map_err(|_| unavailable())?;
    if rows.len() > ids.len() {
        return Err(unverified());
    }
    rows.into_iter()
        .map(|row| {
            let listing_id = row.try_get("", "id").map_err(|_| unverified())?;
            let product_id: Uuid = row
                .try_get("", "master_product_id")
                .map_err(|_| unverified())?;
            let variant_id: Uuid = row
                .try_get("", "master_variant_id")
                .map_err(|_| unverified())?;
            let revision: i64 = row
                .try_get("", "buyer_revision")
                .map_err(|_| unverified())?;
            let terms_version: i32 = row.try_get("", "version").map_err(|_| unverified())?;
            if product_id.is_nil() || variant_id.is_nil() || revision <= 0 || terms_version <= 0 {
                return Err(unverified());
            }
            let status: String = row.try_get("", "status").map_err(|_| unverified())?;
            let approval: String = row
                .try_get("", "approval_status")
                .map_err(|_| unverified())?;
            let status = MarketplaceListingStatus::parse(&status).ok_or_else(unverified)?;
            let approval =
                MarketplaceListingApprovalStatus::parse(&approval).ok_or_else(unverified)?;
            let published: bool = row.try_get("", "published").map_err(|_| unverified())?;
            let price: Option<String> = row
                .try_get("", "pricing_reference")
                .map_err(|_| unverified())?;
            let inventory: Option<String> = row
                .try_get("", "inventory_reference")
                .map_err(|_| unverified())?;
            let eligible = seller_status == MarketplaceSellerStatus::Active
                && status == MarketplaceListingStatus::Active
                && approval == MarketplaceListingApprovalStatus::Approved
                && published
                && has_buyer_terms(price.as_deref(), inventory.as_deref());
            // Both counters are positive PostgreSQL bigints and independently
            // monotonic under the locks above. Either change advances this sum;
            // unrelated sellers never advance or invalidate this listing.
            let source_version = (revision as u64)
                .checked_add(seller_revision)
                .ok_or_else(unverified)?;
            Ok(BuyerOfferObservation {
                tenant_id,
                seller_id,
                market_slug: market.to_owned(),
                channel_slug: channel.to_owned(),
                listing_id,
                product_id,
                variant_id,
                source_version,
                eligible_terms_version: eligible.then_some(terms_version),
            })
        })
        .collect()
}

fn require_claim(context: &PortContext, claim: &str) -> Result<(), PortError> {
    context.require_policy(PortCallPolicy::read())?;
    if context.actor.kind == PortActorKind::Service
        && !context.actor.id.trim().is_empty()
        && context.claims.iter().any(|candidate| candidate == claim)
    {
        return Ok(());
    }
    Err(if claim == BUYER_OFFER_PUBLISH_CLAIM {
        PortError::forbidden(
            "marketplace_listing.buyer_offer_publish_not_admitted",
            "An admitted offer publisher is required",
        )
    } else {
        PortError::forbidden(
            "marketplace_listing.buyer_seller_match_not_admitted",
            "An admitted buyer catalog service is required",
        )
    })
}

fn invalid_scope() -> PortError {
    PortError::validation(
        "marketplace_listing.buyer_offer_scope_invalid",
        "Invalid or unbounded buyer offer scope",
    )
}

fn unavailable() -> PortError {
    PortError::unavailable(
        "marketplace_listing.buyer_offer_lock_unavailable",
        "Could not lock the listing owner state",
    )
}

fn unverified() -> PortError {
    PortError::invariant_violation(
        "marketplace_listing.buyer_offer_unverified",
        "The requested listings or their current terms could not be verified",
    )
}
