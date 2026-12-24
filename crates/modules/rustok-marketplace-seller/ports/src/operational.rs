//! Minimal Seller-owned state for admitted commercial consumers, without admin prose.
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

use crate::MarketplaceSellerStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketplaceSellerOperationalState {
    pub tenant_id: Uuid,
    pub seller_id: Uuid,
    pub status: MarketplaceSellerStatus,
}

#[async_trait]
pub trait MarketplaceSellerOperationalReadPort: Send + Sync {
    /// No row is a confirmed absence in the tenant. Owner/storage failure
    /// is distinct, and this operation does not admit a buyer or load prose.
    async fn read_seller_operational_state(
        &self,
        context: PortContext,
        seller_id: Uuid,
    ) -> Result<Option<MarketplaceSellerOperationalState>, PortError>;
}

/// Proof from the selected Seller owner, fenced in the caller's native
/// transaction. No ORM type belongs to this declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarketplaceSellerBuyerRevision {
    pub tenant_id: Uuid,
    pub seller_id: Uuid,
    pub revision: u64,
    pub status: MarketplaceSellerStatus,
}

#[async_trait]
pub trait MarketplaceSellerBuyerRevisionPort<Tx>: Send + Sync {
    async fn lock_buyer_seller_revision(
        &self,
        transaction: &Tx,
        tenant_id: Uuid,
        seller_id: Uuid,
    ) -> Result<MarketplaceSellerBuyerRevision, PortError>;
}

/// Consumers must not use another Seller's revision, an absent identity or
/// an unbounded counter as the owner proof for an Index publication.
pub fn validate_buyer_seller_revision(
    tenant_id: Uuid,
    seller_id: Uuid,
    proof: &MarketplaceSellerBuyerRevision,
) -> Result<(), PortError> {
    if tenant_id.is_nil()
        || seller_id.is_nil()
        || proof.tenant_id != tenant_id
        || proof.seller_id != seller_id
        || proof.revision == 0
        || proof.revision > i64::MAX as u64
    {
        return Err(PortError::invariant_violation(
            "marketplace_seller.buyer_revision_unverified",
            "The selected seller revision could not be verified",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_buyer_revision_refuses_substituted_or_unbounded_identity() {
        let tenant_id = Uuid::from_u128(1);
        let seller_id = Uuid::from_u128(2);
        let proof = MarketplaceSellerBuyerRevision {
            tenant_id,
            seller_id,
            revision: 3,
            status: MarketplaceSellerStatus::Suspended,
        };
        assert!(validate_buyer_seller_revision(tenant_id, seller_id, &proof).is_ok());
        for wrong in [
            MarketplaceSellerBuyerRevision {
                tenant_id: Uuid::from_u128(4),
                ..proof
            },
            MarketplaceSellerBuyerRevision {
                seller_id: Uuid::from_u128(4),
                ..proof
            },
            MarketplaceSellerBuyerRevision {
                revision: 0,
                ..proof
            },
            MarketplaceSellerBuyerRevision {
                revision: u64::MAX,
                ..proof
            },
        ] {
            assert!(validate_buyer_seller_revision(tenant_id, seller_id, &wrong).is_err());
        }
        assert!(validate_buyer_seller_revision(Uuid::nil(), seller_id, &proof).is_err());
    }
}
