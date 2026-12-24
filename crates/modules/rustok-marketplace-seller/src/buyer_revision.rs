//! Seller-owned fence for native buyer-offer publication.
use async_trait::async_trait;
use rustok_api::PortError;
use rustok_marketplace_seller_ports::{
    MarketplaceSellerBuyerRevision, MarketplaceSellerBuyerRevisionPort, MarketplaceSellerStatus,
    validate_buyer_seller_revision,
};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use std::sync::Arc;
use uuid::Uuid;

pub type NativeMarketplaceSellerBuyerRevisionPort =
    dyn MarketplaceSellerBuyerRevisionPort<DatabaseTransaction>;

struct NativeSellerBuyerRevision;

/// Explicit native composition; the consumer must select the Seller owner.
pub fn in_process_marketplace_seller_buyer_revision_port()
-> Arc<NativeMarketplaceSellerBuyerRevisionPort> {
    Arc::new(NativeSellerBuyerRevision)
}

#[async_trait]
impl MarketplaceSellerBuyerRevisionPort<DatabaseTransaction> for NativeSellerBuyerRevision {
    async fn lock_buyer_seller_revision(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        seller_id: Uuid,
    ) -> Result<MarketplaceSellerBuyerRevision, PortError> {
        let unverified = || {
            PortError::invariant_violation(
                "marketplace_seller.buyer_revision_unverified",
                "The selected seller revision could not be verified",
            )
        };
        if transaction.get_database_backend() != DbBackend::Postgres
            || tenant_id.is_nil()
            || seller_id.is_nil()
        {
            return Err(unverified());
        }
        let row = transaction.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT tenant_id, id AS seller_id, buyer_revision, status FROM marketplace_sellers
             WHERE tenant_id = $1 AND id = $2
               AND EXISTS (
                   SELECT 1 FROM pg_catalog.pg_class installed
                   WHERE installed.oid = pg_catalog.to_regclass('marketplace_sellers')
                     AND installed.relnamespace = pg_catalog.to_regnamespace(pg_catalog.current_schema())
                     AND installed.relkind = 'r' AND installed.relpersistence = 'p'
               )
             FOR SHARE NOWAIT",
            [tenant_id.into(), seller_id.into()],
        )).await.map_err(|_| PortError::unavailable(
            "marketplace_seller.buyer_revision_unavailable",
            "Could not lock the seller owner state",
        ))?.ok_or_else(unverified)?;
        let revision = row
            .try_get::<i64>("", "buyer_revision")
            .ok()
            .and_then(|value| u64::try_from(value).ok())
            .filter(|value| *value > 0)
            .ok_or_else(unverified)?;
        let status: String = row.try_get("", "status").map_err(|_| unverified())?;
        let status = MarketplaceSellerStatus::parse(&status).ok_or_else(unverified)?;
        let proof = MarketplaceSellerBuyerRevision {
            tenant_id: row.try_get("", "tenant_id").map_err(|_| unverified())?,
            seller_id: row.try_get("", "seller_id").map_err(|_| unverified())?,
            revision,
            status,
        };
        validate_buyer_seller_revision(tenant_id, seller_id, &proof)?;
        Ok(proof)
    }
}
