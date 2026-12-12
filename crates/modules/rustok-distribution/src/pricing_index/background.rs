use std::{collections::BTreeSet, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use rustok_pricing::{BasePriceSweepLease, PricingService};
use rustok_product::{ProductVariantReplayPort, ProductVariantReplayScan};
use rustok_runtime::{
    ModuleWorkError, ModuleWorkHandler, ModuleWorkItem, ModuleWorkOutcome, ModuleWorkScheduler,
    ModuleWorkSource,
};
use rustok_tenant::TenantService;
use sea_orm::{DatabaseConnection, DbBackend};
use uuid::Uuid;

use super::{BasePriceIndexDiscoveryRequest, refresh_base_price_index_page};

pub const BASE_PRICE_SWEEP_WORKER: &str = "pricing_index_sweep";
const PAGE_SIZE: usize = 16;
const BUDGET: Duration = Duration::from_secs(30);
const STORAGE_BUDGET: Duration = Duration::from_secs(5);

/// Deployment-selected live authority. Implementations must obtain current
/// delegated contexts for the tenant and full active scope set. Never recover
/// credentials or grants from a scheduler item or manufacture a service actor.
#[async_trait]
pub trait BasePriceSweepContexts: Send + Sync {
    async fn current_contexts(
        &self,
        tenant: Uuid,
        correlation: Uuid,
        budget: Duration,
    ) -> Result<(PortContext, Vec<(PortContext, String)>), PortError>;
}

/// Explicit opt-in for a host that already owns the selected Pricing service,
/// Product replay port and context provider. Does not enable any tenant,
/// install credentials, spawn a task, or register a storefront route.
pub async fn register_base_price_sweep_worker(
    scheduler: &ModuleWorkScheduler,
    index_db: DatabaseConnection,
    pricing: Arc<PricingService>,
    product: Arc<dyn ProductVariantReplayPort>,
    authority: Arc<dyn BasePriceSweepContexts>,
    tenant_owner: TenantService,
    tenants: Vec<Uuid>,
) -> Result<(), ModuleWorkError> {
    let unique: BTreeSet<_> = tenants.iter().copied().collect();
    if index_db.get_database_backend() != DbBackend::Postgres
        || !(1..=256).contains(&tenants.len())
        || unique.len() != tenants.len()
        || unique.contains(&Uuid::nil())
    {
        return Err(ModuleWorkError::Handler(
            "invalid Pricing sweep deployment binding".into(),
        ));
    }
    let worker = Arc::new(BasePriceSweepWorker {
        index_db,
        pricing,
        product,
        authority,
        tenant_owner,
        tenants,
    });
    scheduler.register(worker.clone(), worker).await
}

struct BasePriceSweepWorker {
    index_db: DatabaseConnection,
    pricing: Arc<PricingService>,
    product: Arc<dyn ProductVariantReplayPort>,
    authority: Arc<dyn BasePriceSweepContexts>,
    tenant_owner: TenantService,
    tenants: Vec<Uuid>,
}

impl BasePriceSweepWorker {
    fn lease(&self, item: &ModuleWorkItem) -> Result<BasePriceSweepLease, ModuleWorkError> {
        let lease: BasePriceSweepLease =
            serde_json::from_value(item.payload.clone()).map_err(|_| source_failure())?;
        if item.worker_slug != BASE_PRICE_SWEEP_WORKER
            || lease.tenant_id != item.tenant_id
            || !self.tenants.contains(&lease.tenant_id)
            || lease.configuration_id != item.id
            || lease.lease_id.is_nil()
            || Uuid::parse_str(&item.lease_token).ok() != Some(lease.lease_id)
        {
            return Err(source_failure());
        }
        Ok(lease)
    }
}

#[async_trait]
impl ModuleWorkSource for BasePriceSweepWorker {
    async fn claim(&self, worker_slug: &str) -> Result<Option<ModuleWorkItem>, ModuleWorkError> {
        if worker_slug != BASE_PRICE_SWEEP_WORKER {
            return Err(source_failure());
        }
        tokio::time::timeout(STORAGE_BUDGET, async {
            // An inactive company must not consume a scheduler tick or advance
            // its retry time. Auth still rechecks live admission after claim.
            let active = self
                .tenant_owner
                .filter_active_tenant_ids_postgres(&self.tenants)
                .await
                .map_err(|_| {
                    ModuleWorkError::Source("Pricing sweep tenant selection unavailable".into())
                })?;
            self.pricing
                .claim_base_price_sweep(&active)
                .await
                .map_err(|_| source_failure())
        })
        .await
        .map_err(|_| source_failure())??
        .map(|lease| {
            Ok(ModuleWorkItem {
                id: lease.configuration_id,
                tenant_id: lease.tenant_id,
                worker_slug: BASE_PRICE_SWEEP_WORKER.to_owned(),
                lease_token: lease.lease_id.to_string(),
                payload: serde_json::to_value(lease).map_err(|_| source_failure())?,
            })
        })
        .transpose()
    }

    async fn complete(
        &self,
        item: &ModuleWorkItem,
        outcome: ModuleWorkOutcome,
    ) -> Result<(), ModuleWorkError> {
        // A successful handler advances the exact leased cursor. Errors only
        // release the matching lease with backoff and keep the cursor unchanged.
        if outcome != ModuleWorkOutcome::Completed {
            tokio::time::timeout(
                STORAGE_BUDGET,
                self.pricing
                    .finish_base_price_sweep(&self.lease(item)?, None, false),
            )
            .await
            .map_err(|_| source_failure())?
            .map_err(|_| source_failure())?;
        }
        Ok(())
    }
}

#[async_trait]
impl ModuleWorkHandler for BasePriceSweepWorker {
    fn worker_slug(&self) -> &'static str {
        BASE_PRICE_SWEEP_WORKER
    }

    async fn execute(&self, item: ModuleWorkItem) -> Result<ModuleWorkOutcome, ModuleWorkError> {
        let lease = self.lease(&item)?;
        let page = tokio::time::timeout(BUDGET, async {
            if !self
                .pricing
                .base_price_sweep_is_current(&lease)
                .await
                .map_err(|_| source_failure())?
            {
                return Err(source_failure());
            }
            let (context, scopes) = self
                .authority
                .current_contexts(lease.tenant_id, lease.lease_id, BUDGET)
                .await
                .map_err(|_| {
                    ModuleWorkError::Handler("Pricing sweep authority unavailable".into())
                })?;
            let request = BasePriceIndexDiscoveryRequest {
                context,
                scopes,
                scan: ProductVariantReplayScan {
                    after_variant_id: lease.after_variant_id,
                    limit: PAGE_SIZE,
                },
            };
            refresh_base_price_index_page(
                &self.index_db,
                &self.pricing,
                self.product.as_ref(),
                request,
                Some(&lease),
            )
            .await
            .map_err(|_| ModuleWorkError::Handler("Pricing sweep page could not be applied".into()))
        })
        .await
        .map_err(|_| ModuleWorkError::Handler("Pricing sweep exhausted its budget".into()))??;
        if !tokio::time::timeout(
            STORAGE_BUDGET,
            self.pricing
                .finish_base_price_sweep(&lease, page.next_after_variant_id, true),
        )
        .await
        .map_err(|_| source_failure())?
        .map_err(|_| source_failure())?
        {
            return Ok(ModuleWorkOutcome::Held {
                message: "Pricing sweep lease is no longer current".into(),
            });
        }
        Ok(ModuleWorkOutcome::Completed)
    }
}

fn source_failure() -> ModuleWorkError {
    ModuleWorkError::Source("Pricing sweep lease unavailable or invalid".into())
}
