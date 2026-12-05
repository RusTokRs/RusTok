use std::{collections::HashSet, convert::Infallible, future::Future, sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use rustok_product::services::{
    CanonicalProductIndexRefreshEventFactory, ProductIndexRefreshRelayError,
    ProductIndexRefreshRelayStep, ProductIndexRefreshRelayStepOutcome,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use uuid::Uuid;

const TENANTS_ENV: &str = "RUSTOK_PRODUCT_INDEX_REFRESH_TENANTS";
const POLL_MS_ENV: &str = "RUSTOK_PRODUCT_INDEX_REFRESH_POLL_MS";
const MAX_TENANTS: usize = 128;
const CONCURRENT_TENANTS: usize = 4;
const STEPS_PER_STREAM: usize = 8;
const STREAM_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct IndexRefresh {
    tenants: Vec<Uuid>,
    interval: Duration,
}

impl IndexRefresh {
    pub(super) fn from_environment() -> Result<Option<Self>> {
        let raw = match std::env::var(TENANTS_ENV) {
            Ok(raw) => raw,
            Err(std::env::VarError::NotPresent) => {
                if std::env::var_os(POLL_MS_ENV).is_some() {
                    bail!("{POLL_MS_ENV} requires {TENANTS_ENV}");
                }
                return Ok(None);
            }
            Err(error) => return Err(error).context(TENANTS_ENV),
        };
        let mut tenants = Vec::new();
        let mut seen = HashSet::new();
        for entry in raw.split(',') {
            let tenant = Uuid::parse_str(entry.trim())
                .ok()
                .filter(|id| !id.is_nil() && seen.insert(*id))
                .filter(|_| tenants.len() < MAX_TENANTS)
                .ok_or_else(|| {
                    anyhow!("{TENANTS_ENV} requires 1 to {MAX_TENANTS} distinct non-nil UUIDs")
                })?;
            tenants.push(tenant);
        }
        let ms = super::optional_u64(POLL_MS_ENV, 1000)?;
        if !(100..=60_000).contains(&ms) {
            bail!("{POLL_MS_ENV} must be in 100..=60000");
        }
        Ok(Some(Self {
            tenants,
            interval: Duration::from_millis(ms),
        }))
    }

    pub(super) async fn verify_schema(&self, db: &DatabaseConnection) -> Result<()> {
        db.execute_unprepared(
            "SELECT tenant_id, stream_kind, last_sequence_no FROM product_index_refresh_relay_cursors LIMIT 0",
        )
        .await
        .map_err(|_| super::schema_preflight_error("product_index_refresh_relay_cursors"))?;
        let ordered = db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                r#"
            SELECT count(*) = 2 AS ordered
            FROM pg_trigger
            WHERE NOT tgisinternal AND tgenabled IN ('O', 'A')
              AND tgname = 'trg_product_index_refresh_sequence'
              AND tgrelid IN (to_regclass('product_index_locale_refresh_ledger'),
                              to_regclass('product_variant_index_refresh_ledger'))
        "#,
            ))
            .await
            .map_err(|_| anyhow!("Product Index refresh ledger preflight failed"))?
            .and_then(|row| row.try_get::<bool>("", "ordered").ok())
            .unwrap_or(false);
        if !ordered {
            bail!(
                "Product Index refresh publisher requires ordered ledger inserts; apply m20261116_000043_order_product_index_refresh_ledger_commits"
            );
        }
        Ok(())
    }

    pub(super) async fn verify_iggy_causal_history(&self, db: &DatabaseConnection) -> Result<()> {
        let pending_legacy = db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                r#"
                WITH pending AS (
                    SELECT refresh.tenant_id, refresh.product_id, NULL::uuid AS variant_id,
                           refresh.root_event_id
                    FROM product_index_locale_refresh_ledger refresh
                    LEFT JOIN product_index_refresh_relay_cursors progress
                      ON progress.tenant_id = refresh.tenant_id AND progress.stream_kind = 'locale'
                    WHERE refresh.tenant_id = ANY($1::uuid[])
                      AND refresh.sequence_no > COALESCE(progress.last_sequence_no, 0)
                    UNION ALL
                    SELECT refresh.tenant_id, refresh.product_id, refresh.variant_id,
                           refresh.root_event_id
                    FROM product_variant_index_refresh_ledger refresh
                    LEFT JOIN product_index_refresh_relay_cursors progress
                      ON progress.tenant_id = refresh.tenant_id AND progress.stream_kind = 'variant'
                    WHERE refresh.tenant_id = ANY($1::uuid[])
                      AND refresh.sequence_no > COALESCE(progress.last_sequence_no, 0)
                )
                SELECT tenant_id
                FROM pending
                WHERE NOT EXISTS (
                    SELECT 1 FROM product_index_refresh_causes cause
                    WHERE cause.root_event_id = pending.root_event_id
                      AND cause.tenant_id = pending.tenant_id
                      AND cause.product_id = pending.product_id
                      AND (cause.variant_id IS NULL OR cause.variant_id = pending.variant_id)
                )
                LIMIT 1
                "#,
                [self.tenants.clone().into()],
            ))
            .await
            .context("Product Index causal history preflight failed")?;
        if let Some(row) = pending_legacy {
            let tenant_id = row.try_get::<Uuid>("", "tenant_id")?;
            bail!(
                "Tenant {tenant_id} has pending Product Index refreshes without owner causal evidence. Drain its legacy refresh ledger and Outbox before binding the Iggy journal."
            );
        }
        Ok(())
    }

    pub(super) async fn run(
        self,
        step: ProductIndexRefreshRelayStep<CanonicalProductIndexRefreshEventFactory>,
    ) -> Infallible {
        let step = Arc::new(step);
        tracing::info!(
            tenants = self.tenants.len(),
            "Product Index refresh publisher started"
        );
        let mut ticks = tokio::time::interval(self.interval);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            for tenants in self.tenants.chunks(CONCURRENT_TENANTS) {
                let mut batch = tokio::task::JoinSet::new();
                for &tenant in tenants {
                    let step = step.clone();
                    batch.spawn(async move {
                        tokio::join!(
                            drain(tenant, "locale", || step.publish_next_locale(tenant)),
                            drain(tenant, "variant", || step.publish_next_variant(tenant)),
                        );
                    });
                }
                while let Some(result) = batch.join_next().await {
                    if let Err(error) = result {
                        tracing::error!(%error, "Product Index refresh publisher task failed");
                    }
                }
            }
        }
    }
}

async fn drain<F>(tenant: Uuid, stream: &str, mut publish: impl FnMut() -> F)
where
    F: Future<Output = Result<ProductIndexRefreshRelayStepOutcome, ProductIndexRefreshRelayError>>,
{
    let batch = async {
        for _ in 0..STEPS_PER_STREAM {
            match publish().await? {
                ProductIndexRefreshRelayStepOutcome::Published { .. }
                | ProductIndexRefreshRelayStepOutcome::CursorAdvanced { .. } => {}
                ProductIndexRefreshRelayStepOutcome::Idle { .. } => break,
            }
        }
        Ok::<_, ProductIndexRefreshRelayError>(())
    };
    match tokio::time::timeout(STREAM_TIMEOUT, batch).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(tenant_id = %tenant, stream, %error, "Product Index refresh publication failed")
        }
        Err(_) => {
            tracing::warn!(tenant_id = %tenant, stream, "Product Index refresh publication timed out")
        }
    }
}
