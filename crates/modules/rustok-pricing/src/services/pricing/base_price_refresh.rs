//! Private Pricing storage operations for the trusted embedded Index reconciler.

use std::collections::{BTreeMap, BTreeSet};

use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, Statement};
use uuid::Uuid;

use super::{PricingService, StorefrontVariantBasePriceSnapshot};

impl PricingService {
    /// Intersect pending work with one owner-admitted snapshot. A newer SKU
    /// revision stays pending for a fresh batch; it cannot borrow this snapshot.
    pub async fn pending_storefront_base_price_refreshes(
        &self,
        snapshot: &StorefrontVariantBasePriceSnapshot,
    ) -> Result<BTreeSet<Uuid>, DbErr> {
        let expected: BTreeMap<_, _> = snapshot
            .items()
            .iter()
            .map(|row| (row.item.variant_id, row.base_price_revision))
            .collect();
        let ids = expected.keys().copied().collect::<Vec<_>>();
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT variant_id, revision FROM pricing_base_price_revisions
                 WHERE refreshed_revision < revision AND variant_id = ANY($1::uuid[])",
                [ids.into()],
            ))
            .await?;
        let mut pending = BTreeSet::new();
        for row in rows {
            let id: Uuid = row.try_get("", "variant_id")?;
            let revision: i64 = row.try_get("", "revision")?;
            if expected.get(&id) == Some(&revision) {
                pending.insert(id);
            }
        }
        Ok(pending)
    }

    /// Call only from the trusted embedded reconciler, after every configured
    /// scope has durably applied these exact versions. The snapshot bounds the
    /// eligible IDs and gives the comparison values. A racing write wins.
    pub async fn complete_storefront_base_price_refreshes(
        &self,
        snapshot: &StorefrontVariantBasePriceSnapshot,
        pending: &BTreeSet<Uuid>,
    ) -> Result<usize, DbErr> {
        let (ids, revisions): (Vec<_>, Vec<_>) = snapshot
            .items()
            .iter()
            .filter(|row| pending.contains(&row.item.variant_id))
            .map(|row| (row.item.variant_id, row.base_price_revision))
            .unzip();
        if ids.is_empty() {
            return Ok(0);
        }
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT pricing_complete_base_price_refresh(variant_id, revision) AS applied
                 FROM unnest($1::uuid[], $2::bigint[]) AS work(variant_id, revision)
                 ORDER BY variant_id",
                [ids.into(), revisions.into()],
            ))
            .await?;
        let mut completed = 0;
        for row in rows {
            completed += usize::from(row.try_get::<bool>("", "applied")?);
        }
        Ok(completed)
    }
}
