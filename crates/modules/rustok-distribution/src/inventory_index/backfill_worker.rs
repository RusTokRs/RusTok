use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use rustok_api::{
    ModuleWorkError, ModuleWorkHandler, ModuleWorkItem, ModuleWorkOutcome, ModuleWorkSource,
};
use rustok_auth::WorkerServiceContextRuntime;
use rustok_inventory::source_history::InventoryChannelBackfillKey;
use rustok_runtime::{HostRuntimeContext, ModuleWorkRegistration, ModuleWorkScheduler};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use super::{
    channel_projection::{ChannelStockRefreshError, StockBatch, refresh_batch},
    source::InventoryStockSource,
};

const WORKER: &str = "inventory_channel_stock_backfill";
const PAGE_SIZE: usize = 32;

#[derive(Clone)]
pub(super) struct BackfillTarget {
    pub tenant_id: Uuid,
    pub key: InventoryChannelBackfillKey,
}

pub(super) struct BackfillRegistration(pub Vec<BackfillTarget>);

#[async_trait]
impl ModuleWorkRegistration for BackfillRegistration {
    async fn register(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        self.register_pages(host, scheduler, PAGE_SIZE).await
    }
}

impl BackfillRegistration {
    pub(super) async fn register_pages(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
        page_size: usize,
    ) -> Result<(), ModuleWorkError> {
        let authority = host
            .shared_get::<WorkerServiceContextRuntime>()
            .ok_or_else(|| {
                ModuleWorkError::Source("inventory.channel_backfill_authority_missing".into())
            })?;
        let db = host.db_clone();
        let worker = Arc::new(BackfillWorker {
            source: InventoryStockSource::new(db.clone(), Some(authority)),
            db,
            targets: self.0.clone(),
            next: AtomicUsize::new(0),
            page_size,
        });
        scheduler.register(worker.clone(), worker).await
    }
}

struct BackfillWorker {
    source: InventoryStockSource,
    db: DatabaseConnection,
    targets: Vec<BackfillTarget>,
    next: AtomicUsize,
    page_size: usize,
}

#[async_trait]
impl ModuleWorkSource for BackfillWorker {
    async fn claim(&self, worker_slug: &str) -> Result<Option<ModuleWorkItem>, ModuleWorkError> {
        if worker_slug != WORKER || self.targets.is_empty() {
            return Ok(None);
        }
        // The scheduler selects a configured scope. Its durable exclusion
        // and cursor are owned by the page transaction, not this ordinal.
        let ordinal = self.next.fetch_add(1, Ordering::Relaxed) % self.targets.len();
        let id = Uuid::new_v4();
        Ok(Some(ModuleWorkItem {
            id,
            tenant_id: self.targets[ordinal].tenant_id,
            worker_slug: WORKER.into(),
            lease_token: id.to_string(),
            payload: serde_json::json!(ordinal),
        }))
    }

    async fn complete(
        &self,
        _item: &ModuleWorkItem,
        outcome: ModuleWorkOutcome,
    ) -> Result<(), ModuleWorkError> {
        if let ModuleWorkOutcome::Retryable { message } = outcome {
            tracing::warn!(
                worker = WORKER,
                reason = message,
                "Inventory backfill page not advanced"
            );
        }
        Ok(())
    }
}

#[async_trait]
impl ModuleWorkHandler for BackfillWorker {
    fn worker_slug(&self) -> &'static str {
        WORKER
    }

    async fn execute(&self, item: ModuleWorkItem) -> Result<ModuleWorkOutcome, ModuleWorkError> {
        let target = item
            .payload
            .as_u64()
            .and_then(|ordinal| usize::try_from(ordinal).ok())
            .and_then(|ordinal| self.targets.get(ordinal))
            .filter(|target| item.worker_slug == WORKER && target.tenant_id == item.tenant_id)
            .ok_or_else(|| {
                ModuleWorkError::Handler("inventory.channel_backfill_invalid_work".into())
            })?;
        tokio::time::timeout(Duration::from_secs(30), async {
            let (context, baseline) = match self
                .source
                .authenticated_baseline(target.tenant_id, item.id)
                .await
            {
                Ok(scope) => scope,
                Err(error) if error.code() == "inventory_source_baseline_unavailable" => {
                    return Ok(ModuleWorkOutcome::Held {
                        message: error.code().to_owned(),
                    });
                }
                Err(error) => return Err(ModuleWorkError::Handler(error.code().to_owned())),
            };
            let key = &target.key;
            let context = context.with_channel(key.channel_slug.as_str());
            match refresh_batch(
                &self.db,
                &context,
                baseline,
                StockBatch::Scheduled {
                    key,
                    limit: self.page_size,
                },
                key.index_storage_id,
                &[(key.channel_id, key.channel_slug.as_str())],
                false,
            )
            .await
            {
                Ok(_) => Ok(ModuleWorkOutcome::Completed),
                Err(ChannelStockRefreshError::Busy) => Ok(ModuleWorkOutcome::Held {
                    message: "inventory.channel_backfill_busy".into(),
                }),
                Err(ChannelStockRefreshError::ChannelNotCurrent) => Ok(ModuleWorkOutcome::Held {
                    message: "inventory.channel_backfill_channel_not_active".into(),
                }),
                Err(_) => Err(ModuleWorkError::Handler(
                    "inventory.channel_backfill_page_failed".into(),
                )),
            }
        })
        .await
        .map_err(|_| ModuleWorkError::Handler("inventory.channel_backfill_timeout".into()))?
    }
}
