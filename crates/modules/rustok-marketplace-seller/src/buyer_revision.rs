//! Seller-owned fence for native buyer-offer publication.
use rustok_api::PortError;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, Statement};
use uuid::Uuid;

use crate::MarketplaceSellerStatus;

/// Lock the retained operational state until the caller finishes the owner
/// transaction. No administrative profile fields are read.
pub async fn lock_buyer_seller_revision(
    transaction: &DatabaseTransaction,
    tenant_id: Uuid,
    seller_id: Uuid,
) -> Result<(u64, MarketplaceSellerStatus), PortError> {
    let unverified = || {
        PortError::invariant_violation(
            "marketplace_seller.buyer_revision_unverified",
            "The selected seller revision could not be verified",
        )
    };
    if transaction.get_database_backend() != DbBackend::Postgres {
        return Err(unverified());
    }
    let row = transaction.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT buyer_revision, status FROM marketplace_sellers
         WHERE tenant_id = $1 AND id = $2
           AND pg_catalog.to_regclass('marketplace_sellers') =
               pg_catalog.to_regclass(pg_catalog.format('%I.marketplace_sellers', pg_catalog.current_schema()))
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
    Ok((revision, status))
}
