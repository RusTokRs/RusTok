//! Private Pricing storage operations for the trusted embedded Index reconciler.

use std::collections::{BTreeMap, BTreeSet};

use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, Statement, TransactionTrait};
use uuid::Uuid;

use super::{PricingService, StorefrontVariantBasePriceSnapshot};

fn configuration_scope(
    snapshots: &[StorefrontVariantBasePriceSnapshot],
) -> Result<(Uuid, serde_json::Value), DbErr> {
    let tenant_id = snapshots
        .first()
        .ok_or_else(|| DbErr::Custom("Pricing refresh requires at least one price scope".into()))?
        .tenant_id();
    let scopes: BTreeSet<_> = snapshots
        .iter()
        .map(|s| (s.channel_id(), s.channel_slug(), s.currency_code()))
        .collect();
    if snapshots.len() != scopes.len()
        || scopes.len() > 8
        || snapshots.iter().any(|s| s.tenant_id() != tenant_id)
    {
        return Err(DbErr::Custom(
            "Pricing refresh scopes are inconsistent".into(),
        ));
    }
    Ok((tenant_id, serde_json::json!(scopes)))
}

impl PricingService {
    /// Require the complete, preprovisioned scope set. A refresh never installs
    /// or changes the configuration implicitly.
    pub async fn require_base_price_refresh_configuration(
        &self,
        snapshots: &[StorefrontVariantBasePriceSnapshot],
    ) -> Result<Uuid, DbErr> {
        let (tenant_id, scopes) = configuration_scope(snapshots)?;
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT configuration_id FROM pricing_base_price_refresh_config
             WHERE tenant_id = $1 AND scopes = $2",
                [tenant_id.into(), scopes.into()],
            ))
            .await?
            .ok_or_else(|| {
                DbErr::Custom(
                    "Pricing refresh scopes do not match the installed configuration".into(),
                )
            })?;
        row.try_get("", "configuration_id")
    }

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
        snapshots: &[StorefrontVariantBasePriceSnapshot],
        configuration_id: Uuid,
        pending: &BTreeSet<Uuid>,
    ) -> Result<usize, DbErr> {
        let (tenant_id, scopes) = configuration_scope(snapshots)?;
        let (ids, revisions): (Vec<_>, Vec<_>) = snapshots[0]
            .items()
            .iter()
            .filter(|row| pending.contains(&row.item.variant_id))
            .map(|row| (row.item.variant_id, row.base_price_revision))
            .unzip();
        if ids.is_empty() {
            return Ok(0);
        }
        let tx = self.db.begin().await?;
        let binding = tx
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT 1 FROM pricing_base_price_refresh_config
             WHERE tenant_id = $1 AND configuration_id = $2 AND scopes = $3
             FOR SHARE",
                [tenant_id.into(), configuration_id.into(), scopes.into()],
            ))
            .await?;
        if binding.is_none() {
            tx.rollback().await?;
            return Err(DbErr::Custom(
                "Pricing refresh configuration changed before completion".into(),
            ));
        }
        let rows = tx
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
        tx.commit().await?;
        Ok(completed)
    }
}
