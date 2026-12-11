use sea_orm::{ConnectionTrait, DatabaseBackend, DbErr, Statement};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::PricingService;

/// Scheduler correlation, not authority to read or mutate Product or Index.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BasePriceSweepLease {
    pub tenant_id: Uuid,
    pub configuration_id: Uuid,
    pub lease_id: Uuid,
    pub after_variant_id: Option<Uuid>,
}

impl PricingService {
    /// Return price scope selectors for an explicitly enabled tenant sweep.
    /// The application still verifies every canonical scope and the generation
    /// when it applies; these selectors alone convey no authority.
    pub async fn base_price_sweep_scopes(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<(String, String)>, DbErr> {
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT scopes FROM pricing_base_price_refresh_config
             WHERE tenant_id = $1 AND sweep_due_at IS NOT NULL AND index_storage_id IS NOT NULL",
                [tenant_id.into()],
            ))
            .await?
            .ok_or_else(|| DbErr::Custom("Pricing sweep configuration unavailable".into()))?;
        let scopes: serde_json::Value = row.try_get("", "scopes")?;
        let scopes: Vec<(Uuid, String, String)> = serde_json::from_value(scopes)
            .map_err(|_| DbErr::Custom("invalid Pricing sweep scope set".into()))?;
        if !(1..=8).contains(&scopes.len())
            || scopes.iter().any(|(id, slug, currency)| {
                id.is_nil()
                    || slug.trim().is_empty()
                    || slug.len() > 255
                    || slug.contains('\0')
                    || currency.len() != 3
                    || !currency.bytes().all(|c| c.is_ascii_uppercase())
            })
        {
            return Err(DbErr::Custom("invalid Pricing sweep scope set".into()));
        }
        Ok(scopes
            .into_iter()
            .map(|(_, slug, currency)| (slug, currency))
            .collect())
    }

    /// Claim one due tenant from the host's explicit allowlist. A tenant with
    /// no due date or destination binding has not enabled background scans.
    pub async fn claim_base_price_sweep(
        &self,
        tenant_ids: &[Uuid],
    ) -> Result<Option<BasePriceSweepLease>, DbErr> {
        if tenant_ids.is_empty() {
            return Ok(None);
        }
        let lease_id = Uuid::new_v4();
        let row = self.db.query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "WITH candidate AS (
                 SELECT tenant_id FROM pricing_base_price_refresh_config
                 WHERE tenant_id = ANY($1::uuid[]) AND index_storage_id IS NOT NULL
                   AND sweep_due_at <= clock_timestamp()
                   AND (sweep_lease_until IS NULL OR sweep_lease_until <= clock_timestamp())
                 ORDER BY sweep_due_at, tenant_id
                 LIMIT 1 FOR UPDATE SKIP LOCKED
             )
             UPDATE pricing_base_price_refresh_config c
                 SET sweep_lease_id = $2, sweep_lease_until = clock_timestamp() + INTERVAL '90 seconds'
             FROM candidate
             WHERE c.tenant_id = candidate.tenant_id
             RETURNING c.tenant_id, c.configuration_id, c.sweep_after_variant_id",
            [tenant_ids.to_vec().into(), lease_id.into()],
        )).await?;
        row.map(|row| {
            Ok(BasePriceSweepLease {
                tenant_id: row.try_get("", "tenant_id")?,
                configuration_id: row.try_get("", "configuration_id")?,
                lease_id,
                after_variant_id: row.try_get("", "sweep_after_variant_id")?,
            })
        })
        .transpose()
    }

    pub async fn base_price_sweep_is_current(
        &self,
        lease: &BasePriceSweepLease,
    ) -> Result<bool, DbErr> {
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "SELECT 1 FROM pricing_base_price_refresh_config
             WHERE tenant_id = $1 AND configuration_id = $2 AND sweep_lease_id = $3
               AND sweep_due_at IS NOT NULL AND sweep_lease_until > clock_timestamp()
               AND sweep_after_variant_id IS NOT DISTINCT FROM $4",
                [
                    lease.tenant_id.into(),
                    lease.configuration_id.into(),
                    lease.lease_id.into(),
                    lease.after_variant_id.into(),
                ],
            ))
            .await?;
        Ok(row.is_some())
    }

    /// Successful continuation advances the cursor; end-of-sweep resets it.
    /// Failed pages keep their cursor and retry after a short pause.
    pub async fn finish_base_price_sweep(
        &self,
        lease: &BasePriceSweepLease,
        next_after: Option<Uuid>,
        advance: bool,
    ) -> Result<bool, DbErr> {
        if advance
            && next_after.is_some_and(|id| {
                id.is_nil()
                    || lease
                        .after_variant_id
                        .is_some_and(|previous| id <= previous)
            })
        {
            return Err(DbErr::Custom("invalid Pricing sweep continuation".into()));
        }
        let result = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE pricing_base_price_refresh_config
             SET sweep_after_variant_id = CASE WHEN $4 THEN $5 ELSE sweep_after_variant_id END,
                 sweep_due_at = clock_timestamp() + CASE
                     WHEN NOT $4 THEN INTERVAL '5 seconds'
                     WHEN $5::uuid IS NULL THEN INTERVAL '30 seconds'
                     ELSE INTERVAL '1 second'
                 END,
                 sweep_lease_id = NULL, sweep_lease_until = NULL
             WHERE tenant_id = $1 AND configuration_id = $2 AND sweep_lease_id = $3
               AND sweep_due_at IS NOT NULL AND sweep_lease_until > clock_timestamp()
               AND sweep_after_variant_id IS NOT DISTINCT FROM $6",
                [
                    lease.tenant_id.into(),
                    lease.configuration_id.into(),
                    lease.lease_id.into(),
                    advance.into(),
                    next_after.into(),
                    lease.after_variant_id.into(),
                ],
            ))
            .await?;
        Ok(result.rows_affected() == 1)
    }
}
