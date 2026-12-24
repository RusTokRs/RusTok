//! Buyer-facing catalog matching over an already admitted, bounded Product selection.
use std::{collections::BTreeMap, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind};
use rustok_marketplace_seller_ports::{
    MarketplaceSellerOperationalReadPort, MarketplaceSellerStatus,
};
use sea_orm::{
    ColumnTrait, Condition, DatabaseConnection, EntityTrait, FromQueryResult, JoinType,
    QueryFilter, QuerySelect, RelationTrait,
    sea_query::{Expr, ExprTrait},
};
use uuid::Uuid;

use crate::{
    MarketplaceListingApprovalStatus, MarketplaceListingStatus,
    entities::{listing, listing_terms},
};

pub const BUYER_SELLER_MATCH_CLAIM: &str = "marketplace.listing.buyer-seller-match";
pub const MAX_BUYER_SELLER_CANDIDATES: usize = 128;
const MAX_BUDGET_MS: u64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuyerSellerCandidate {
    pub product_id: Uuid,
    pub variant_id: Uuid,
}

/// The host supplies a complete, already buyer-visible candidate set and one
/// selected market and channel. This does not enumerate a seller's catalog.
#[derive(Debug, Clone)]
pub struct BuyerSellerMatchRequest {
    pub seller_id: Uuid,
    pub market_slug: String,
    pub channel_slug: String,
    pub candidates: Vec<BuyerSellerCandidate>,
}

/// Stable listing identity, not a quote or a claim of available stock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuyerSellerOfferMatch {
    pub listing_id: Uuid,
    pub seller_id: Uuid,
    pub candidate: BuyerSellerCandidate,
    pub terms_version: i32,
}

#[async_trait]
pub trait MarketplaceBuyerSellerMatchPort: Send + Sync {
    /// Returns matches in candidate order. A confirmed inactive/missing seller
    /// has no matches. Unavailable owners or inconsistent facts are errors.
    async fn match_buyer_seller_offers(
        &self,
        context: PortContext,
        request: BuyerSellerMatchRequest,
    ) -> Result<Vec<BuyerSellerOfferMatch>, PortError>;
}

/// Explicit native composition. Administrative Listing ports are unchanged.
pub struct MarketplaceBuyerSellerMatcher {
    db: DatabaseConnection,
    seller: Arc<dyn MarketplaceSellerOperationalReadPort>,
}

impl MarketplaceBuyerSellerMatcher {
    pub fn new(
        db: DatabaseConnection,
        seller: Arc<dyn MarketplaceSellerOperationalReadPort>,
    ) -> Self {
        Self { db, seller }
    }
}

#[derive(FromQueryResult)]
struct CurrentListing {
    id: Uuid,
    master_product_id: Uuid,
    master_variant_id: Uuid,
    current_terms_version: i32,
    terms_id: Option<Uuid>,
    pricing_reference: Option<String>,
    inventory_reference: Option<String>,
}

#[async_trait]
impl MarketplaceBuyerSellerMatchPort for MarketplaceBuyerSellerMatcher {
    async fn match_buyer_seller_offers(
        &self,
        context: PortContext,
        request: BuyerSellerMatchRequest,
    ) -> Result<Vec<BuyerSellerOfferMatch>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if context.actor.kind != PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == BUYER_SELLER_MATCH_CLAIM)
        {
            return Err(PortError::forbidden(
                "marketplace_listing.buyer_seller_match_not_admitted",
                "An admitted buyer catalog service is required",
            ));
        }
        let tenant = context.tenant_id.parse::<Uuid>().map_err(|_| invalid())?;
        let budget = context
            .deadline_ms
            .filter(|ms| (1..=MAX_BUDGET_MS).contains(ms))
            .ok_or_else(invalid)?;
        if tenant.is_nil()
            || request.seller_id.is_nil()
            || !valid_slug(&request.market_slug)
            || !valid_slug(&request.channel_slug)
            || context.channel.as_deref() != Some(request.channel_slug.as_str())
            || request.candidates.len() > MAX_BUYER_SELLER_CANDIDATES
        {
            return Err(invalid());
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
            return Err(invalid());
        }
        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        let deadline = tokio::time::Instant::now() + Duration::from_millis(budget);
        let matches = tokio::time::timeout_at(deadline, async {
            let terms = listing::Relation::Terms.def().on_condition(|left, right| {
                Condition::all()
                    .add(
                        Expr::col((left.clone(), listing::Column::TenantId))
                            .equals((right.clone(), listing_terms::Column::TenantId)),
                    )
                    .add(
                        Expr::col((left, listing::Column::CurrentTermsVersion))
                            .equals((right, listing_terms::Column::Version)),
                    )
            });
            // Match only the exact current term. A left join distinguishes
            // inconsistent retained data from a confirmed non-match.
            let rows = listing::Entity::find()
                .select_only()
                .columns([
                    listing::Column::Id,
                    listing::Column::MasterProductId,
                    listing::Column::MasterVariantId,
                    listing::Column::CurrentTermsVersion,
                ])
                .column_as(listing_terms::Column::Id, "terms_id")
                .columns([
                    listing_terms::Column::PricingReference,
                    listing_terms::Column::InventoryReference,
                ])
                .join(JoinType::LeftJoin, terms)
                .filter(listing::Column::TenantId.eq(tenant))
                .filter(listing::Column::SellerId.eq(request.seller_id))
                .filter(listing::Column::MarketSlug.eq(request.market_slug))
                .filter(listing::Column::ChannelSlug.eq(request.channel_slug))
                .filter(listing::Column::MasterVariantId.is_in(candidates.keys().copied()))
                .filter(listing::Column::Status.eq(MarketplaceListingStatus::Active.as_str()))
                .filter(
                    listing::Column::ApprovalStatus
                        .eq(MarketplaceListingApprovalStatus::Approved.as_str()),
                )
                .filter(listing::Column::PublishedAt.is_not_null())
                .limit((candidates.len() + 1) as u64)
                .into_model::<CurrentListing>()
                .all(&self.db)
                .await
                .map_err(|_| {
                    PortError::unavailable(
                        "marketplace_listing.buyer_match_storage_unavailable",
                        "Listing owner could not evaluate the selected offers",
                    )
                })?;
            let mut seen = BTreeMap::new();
            for row in rows {
                if row.id.is_nil()
                    || row.current_terms_version <= 0
                    || row.terms_id.is_none_or(|id| id.is_nil())
                    || candidates.get(&row.master_variant_id) != Some(&row.master_product_id)
                    || seen.insert(row.master_variant_id, row).is_some()
                {
                    return Err(unverified());
                }
            }
            let mut output = Vec::new();
            for candidate in request.candidates {
                let Some(row) = seen.remove(&candidate.variant_id) else {
                    continue;
                };
                if has_buyer_terms(
                    row.pricing_reference.as_deref(),
                    row.inventory_reference.as_deref(),
                ) {
                    output.push(BuyerSellerOfferMatch {
                        listing_id: row.id,
                        seller_id: request.seller_id,
                        candidate,
                        terms_version: row.current_terms_version,
                    });
                }
            }
            if output.is_empty() {
                return Ok(output);
            }
            // One owner read for the entire selected seller scope. Rejection
            // or transport failure is not evidence that the seller is inactive.
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.as_millis() == 0 {
                return Err(timeout());
            }
            match self
                .seller
                .read_seller_operational_state(context.with_deadline(remaining), request.seller_id)
                .await
            {
                Ok(Some(seller))
                    if seller.tenant_id != tenant || seller.seller_id != request.seller_id =>
                {
                    Err(unverified())
                }
                Ok(Some(seller)) if seller.status == MarketplaceSellerStatus::Active => Ok(output),
                Ok(_) => Ok(Vec::new()),
                Err(error) if error.kind == PortErrorKind::InvariantViolation => Err(unverified()),
                Err(error) if error.kind == PortErrorKind::Timeout => Err(timeout()),
                Err(_) => Err(PortError::unavailable(
                    "marketplace_listing.buyer_match_seller_unavailable",
                    "Seller state could not be verified",
                )),
            }
        })
        .await
        .map_err(|_| timeout())?;
        if tokio::time::Instant::now() >= deadline {
            return Err(timeout());
        }
        matches
    }
}

pub(super) fn has_buyer_terms(price: Option<&str>, inventory: Option<&str>) -> bool {
    [price, inventory]
        .into_iter()
        .all(|reference| reference.is_some_and(|value| !value.trim().is_empty()))
}

pub(super) fn valid_slug(value: &str) -> bool {
    (1..=80).contains(&value.len())
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn invalid() -> PortError {
    PortError::validation(
        "marketplace_listing.buyer_match_invalid",
        "Invalid seller, market, channel or candidate selection",
    )
}

fn unverified() -> PortError {
    PortError::invariant_violation(
        "marketplace_listing.buyer_match_unverified",
        "Listing or seller identity could not be verified",
    )
}

fn timeout() -> PortError {
    PortError::timeout(
        "marketplace_listing.buyer_match_timeout",
        "Seller match deadline elapsed",
    )
}
