//! Locked, bounded Listing-owned buyer eligibility facts for shadow publication.
use std::collections::BTreeSet;

use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError};
use rustok_marketplace_seller::{MarketplaceSellerStatus, lock_buyer_seller_revision};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use uuid::Uuid;

use crate::{
    MAX_BUYER_SELLER_CANDIDATES, MarketplaceListingApprovalStatus, MarketplaceListingStatus,
    buyer_seller_match::{has_buyer_terms, valid_slug},
};

pub const BUYER_OFFER_PUBLISH_CLAIM: &str = "marketplace.listing.buyer-offer-publish";

#[derive(Debug, Clone)]
pub struct BuyerOfferScope {
    pub seller_id: Uuid,
    pub market_slug: String,
    pub listing_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Copy)]
pub struct BuyerOfferObservation {
    pub listing_id: Uuid,
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub source_version: u64,
    /// None is a known inactive offer, not an unverified or missing owner row.
    pub eligible_terms_version: Option<i32>,
}

/// Source and Seller must be native to this PostgreSQL transaction. Exact
/// retained identities are required even when an offer is no longer eligible.
pub async fn lock_buyer_offers(
    transaction: &DatabaseTransaction,
    context: &PortContext,
    scope: &BuyerOfferScope,
) -> Result<Vec<BuyerOfferObservation>, PortError> {
    context.require_policy(PortCallPolicy::read())?;
    if context.actor.kind != PortActorKind::Service
        || context.actor.id.trim().is_empty()
        || !context
            .claims
            .iter()
            .any(|claim| claim == BUYER_OFFER_PUBLISH_CLAIM)
    {
        return Err(PortError::forbidden(
            "marketplace_listing.buyer_offer_publish_not_admitted",
            "An admitted offer publisher is required",
        ));
    }
    let invalid = || {
        PortError::validation(
            "marketplace_listing.buyer_offer_scope_invalid",
            "Invalid or unbounded buyer offer scope",
        )
    };
    let tenant_id = context
        .tenant_id
        .parse::<Uuid>()
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(invalid)?;
    let channel = context
        .channel
        .as_deref()
        .filter(|slug| valid_slug(slug))
        .ok_or_else(invalid)?;
    if transaction.get_database_backend() != DbBackend::Postgres
        || scope.seller_id.is_nil()
        || !valid_slug(&scope.market_slug)
        || !(1..=MAX_BUYER_SELLER_CANDIDATES).contains(&scope.listing_ids.len())
    {
        return Err(invalid());
    }
    let ids = scope.listing_ids.iter().copied().collect::<BTreeSet<_>>();
    if ids.len() != scope.listing_ids.len() || ids.contains(&Uuid::nil()) {
        return Err(invalid());
    }
    let (seller_revision, seller_status) =
        lock_buyer_seller_revision(transaction, tenant_id, scope.seller_id).await?;
    let rows = transaction.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT listing.id, listing.master_product_id, listing.master_variant_id,
                listing.buyer_revision, listing.status, listing.approval_status,
                listing.published_at IS NOT NULL AS published,
                terms.version, terms.pricing_reference, terms.inventory_reference
         FROM marketplace_listings listing
         JOIN marketplace_listing_terms terms ON terms.tenant_id = listing.tenant_id
            AND terms.listing_id = listing.id AND terms.version = listing.current_terms_version
         WHERE listing.tenant_id = $1 AND listing.seller_id = $2
           AND listing.market_slug = $3 AND listing.channel_slug = $4
           AND listing.id IN (SELECT value::uuid FROM pg_catalog.jsonb_array_elements_text($5::jsonb))
           AND pg_catalog.to_regclass('marketplace_listings') =
               pg_catalog.to_regclass(pg_catalog.format('%I.marketplace_listings', pg_catalog.current_schema()))
           AND pg_catalog.to_regclass('marketplace_listing_terms') =
               pg_catalog.to_regclass(pg_catalog.format('%I.marketplace_listing_terms', pg_catalog.current_schema()))
         ORDER BY listing.id FOR SHARE OF listing, terms NOWAIT",
        [tenant_id.into(), scope.seller_id.into(), scope.market_slug.as_str().into(),
         channel.into(), serde_json::json!(ids).into()],
    )).await.map_err(|_| PortError::unavailable(
        "marketplace_listing.buyer_offer_lock_unavailable",
        "Could not lock the listing owner state",
    ))?;
    if rows.len() != ids.len() {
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
            let source_version = revision as u64 + seller_revision;
            Ok(BuyerOfferObservation {
                listing_id,
                product_id,
                variant_id,
                source_version,
                eligible_terms_version: eligible.then_some(terms_version),
            })
        })
        .collect()
}

fn unverified() -> PortError {
    PortError::invariant_violation(
        "marketplace_listing.buyer_offer_unverified",
        "The requested listings or their current terms could not be verified",
    )
}
