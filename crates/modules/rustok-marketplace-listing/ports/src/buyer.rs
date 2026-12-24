//! Buyer matching and locked observation contracts.
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

pub const BUYER_SELLER_MATCH_CLAIM: &str = "marketplace.listing.buyer-seller-match";
pub const MAX_BUYER_SELLER_CANDIDATES: usize = 128;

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

pub const BUYER_OFFER_PUBLISH_CLAIM: &str = "marketplace.listing.buyer-offer-publish";

#[derive(Debug, Clone)]
pub struct BuyerOfferScope {
    pub seller_id: Uuid,
    pub market_slug: String,
    pub listing_ids: Vec<Uuid>,
}

#[derive(Debug, Clone)]
pub struct BuyerOfferObservation {
    pub tenant_id: Uuid,
    pub seller_id: Uuid,
    pub market_slug: String,
    pub channel_slug: String,
    pub listing_id: Uuid,
    pub product_id: Uuid,
    pub variant_id: Uuid,
    pub source_version: u64,
    /// None is a known inactive offer, not an unverified or missing owner row.
    pub eligible_terms_version: Option<i32>,
}

/// Selected Listing owner participant in the caller-owned transaction.
/// The native implementation locks the Listing and Seller facts; a remote
/// provider cannot claim this capability merely by implementing buyer matching.
#[async_trait]
pub trait MarketplaceBuyerOfferSourcePort<Tx>: Send + Sync {
    async fn lock_buyer_offers(
        &self,
        transaction: &Tx,
        context: &PortContext,
        scope: &BuyerOfferScope,
    ) -> Result<Vec<BuyerOfferObservation>, PortError>;

    async fn lock_buyer_offer_candidates(
        &self,
        transaction: &Tx,
        context: &PortContext,
        request: &BuyerSellerMatchRequest,
    ) -> Result<Vec<BuyerOfferObservation>, PortError>;
}

/// Verify exact returned identities before publishing or comparing Index facts.
pub fn validate_buyer_offer_observations(
    context: &PortContext,
    seller_id: Uuid,
    market: &str,
    rows: &[BuyerOfferObservation],
) -> Result<(), PortError> {
    let invalid = || {
        PortError::invariant_violation(
            "marketplace_listing.buyer_offer_observation_unverified",
            "Selected Listing observation scope could not be verified",
        )
    };
    let tenant = context.tenant_id.parse::<Uuid>().map_err(|_| invalid())?;
    let channel = context.channel.as_deref().ok_or_else(invalid)?;
    let mut listings = std::collections::BTreeSet::new();
    let mut variants = std::collections::BTreeSet::new();
    if tenant.is_nil()
        || seller_id.is_nil()
        || rows.len() > MAX_BUYER_SELLER_CANDIDATES
        || rows.iter().any(|row| {
            row.tenant_id != tenant
                || row.seller_id != seller_id
                || row.market_slug != market
                || row.channel_slug != channel
                || row.listing_id.is_nil()
                || row.product_id.is_nil()
                || row.variant_id.is_nil()
                || row.source_version < 2
                || row.source_version > (i64::MAX as u64) * 2
                || row
                    .eligible_terms_version
                    .is_some_and(|version| version <= 0)
                || !listings.insert(row.listing_id)
                || !variants.insert(row.variant_id)
        })
    {
        return Err(invalid());
    }
    Ok(())
}

pub fn validate_buyer_offer_publication(
    context: &PortContext,
    scope: &BuyerOfferScope,
    rows: &[BuyerOfferObservation],
) -> Result<(), PortError> {
    validate_buyer_offer_observations(context, scope.seller_id, &scope.market_slug, rows)?;
    let expected: std::collections::BTreeSet<_> = scope.listing_ids.iter().copied().collect();
    let actual: std::collections::BTreeSet<_> = rows.iter().map(|row| row.listing_id).collect();
    if expected.is_empty() || expected.len() != scope.listing_ids.len() || expected != actual {
        return Err(PortError::invariant_violation(
            "marketplace_listing.buyer_offer_observation_unverified",
            "Selected Listing publication identities could not be verified",
        ));
    }
    Ok(())
}

pub fn validate_buyer_offer_candidates(
    context: &PortContext,
    request: &BuyerSellerMatchRequest,
    rows: &[BuyerOfferObservation],
) -> Result<(), PortError> {
    validate_buyer_offer_observations(context, request.seller_id, &request.market_slug, rows)?;
    let expected: std::collections::BTreeMap<_, _> = request
        .candidates
        .iter()
        .map(|candidate| (candidate.variant_id, candidate.product_id))
        .collect();
    if context.channel.as_deref() != Some(request.channel_slug.as_str())
        || request.candidates.len() > MAX_BUYER_SELLER_CANDIDATES
        || expected.len() != request.candidates.len()
        || expected
            .iter()
            .any(|(variant, product)| variant.is_nil() || product.is_nil())
        || rows
            .iter()
            .any(|row| expected.get(&row.variant_id) != Some(&row.product_id))
    {
        return Err(PortError::invariant_violation(
            "marketplace_listing.buyer_offer_observation_unverified",
            "Selected Listing candidate identities could not be verified",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortActor;

    #[test]
    fn selected_observations_require_exact_scope_and_identity() {
        let tenant = Uuid::from_u128(1);
        let seller = Uuid::from_u128(2);
        let context = PortContext::new(
            tenant.to_string(),
            PortActor::service("index"),
            "en",
            "scope",
        )
        .with_channel("web");
        let row = BuyerOfferObservation {
            tenant_id: tenant,
            seller_id: seller,
            market_slug: "local".into(),
            channel_slug: "web".into(),
            listing_id: Uuid::from_u128(3),
            product_id: Uuid::from_u128(4),
            variant_id: Uuid::from_u128(5),
            source_version: 2,
            eligible_terms_version: Some(1),
        };
        let scope = BuyerOfferScope {
            seller_id: seller,
            market_slug: "local".into(),
            listing_ids: vec![row.listing_id],
        };
        let request = BuyerSellerMatchRequest {
            seller_id: seller,
            market_slug: "local".into(),
            channel_slug: "web".into(),
            candidates: vec![BuyerSellerCandidate {
                product_id: row.product_id,
                variant_id: row.variant_id,
            }],
        };
        assert!(
            validate_buyer_offer_publication(&context, &scope, std::slice::from_ref(&row)).is_ok()
        );
        assert!(
            validate_buyer_offer_candidates(&context, &request, std::slice::from_ref(&row)).is_ok()
        );
        assert!(validate_buyer_offer_candidates(&context, &request, &[]).is_ok());
        assert!(validate_buyer_offer_publication(&context, &scope, &[]).is_err());
        assert!(
            validate_buyer_offer_publication(&context, &scope, &[row.clone(), row.clone()])
                .is_err()
        );
        for bad in [
            BuyerOfferObservation {
                tenant_id: Uuid::from_u128(9),
                ..row.clone()
            },
            BuyerOfferObservation {
                seller_id: Uuid::from_u128(9),
                ..row.clone()
            },
            BuyerOfferObservation {
                market_slug: "foreign".into(),
                ..row.clone()
            },
            BuyerOfferObservation {
                channel_slug: "foreign".into(),
                ..row.clone()
            },
            BuyerOfferObservation {
                source_version: u64::MAX,
                ..row.clone()
            },
            BuyerOfferObservation {
                eligible_terms_version: Some(0),
                ..row.clone()
            },
        ] {
            assert!(
                validate_buyer_offer_publication(&context, &scope, std::slice::from_ref(&bad))
                    .is_err()
            );
            assert!(validate_buyer_offer_candidates(&context, &request, &[bad]).is_err());
        }
        assert!(
            validate_buyer_offer_publication(
                &context,
                &scope,
                &[BuyerOfferObservation {
                    listing_id: Uuid::from_u128(9),
                    ..row.clone()
                }]
            )
            .is_err()
        );
        assert!(
            validate_buyer_offer_candidates(
                &context,
                &request,
                &[BuyerOfferObservation {
                    product_id: Uuid::from_u128(9),
                    ..row.clone()
                }]
            )
            .is_err()
        );
        assert!(
            validate_buyer_offer_candidates(
                &context,
                &request,
                &[BuyerOfferObservation {
                    variant_id: Uuid::from_u128(9),
                    ..row
                }]
            )
            .is_err()
        );
    }
}
