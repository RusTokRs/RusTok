use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rustok_search::{
    DEFAULT_PRODUCT_CHANNEL_REPAIR_TENANT_LIMIT, ProductChannelProjectionReconciler,
};
use tokio::task::JoinHandle;

use crate::error::{Error, Result};
use crate::services::app_lifecycle::{DirectWorkerRegistrationLock, StopHandle};
use crate::services::server_runtime_context::{ServerRuntimeContext, published_worker_running};

const PRODUCT_CHANNEL_REPAIR_RETRY_INTERVAL: Duration = Duration::from_secs(5);
const PRODUCT_CHANNEL_REPAIR_BATCH_INTERVAL: Duration = Duration::from_millis(100);
static PRODUCT_CHANNEL_REPAIR_WORKER_INSTANCE_IDS: AtomicU64 = AtomicU64::new(1);

pub struct ProductChannelProjectionWorkerHandle {
    instance_id: u64,
    _handle: JoinHandle<()>,
}

impl ProductChannelProjectionWorkerHandle {
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    pub(crate) fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

pub fn start_product_channel_projection_reconciliation_if_ready(
    ctx: &ServerRuntimeContext,
) -> Result<()> {
    if !ctx.settings().runtime.runs_background_workers() {
        return Ok(());
    }

    // This public starter may be called outside router bootstrap. Its entire
    // synchronous check -> spawn -> publish path must exclude concurrent
    // starters and shutdown's JoinHandle snapshot.
    let stop = StopHandle::ensure(ctx);
    let registration = DirectWorkerRegistrationLock::ensure(ctx);
    let _registration_guard = registration
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stop.is_stopping() {
        return Err(Error::Message(
            "Product Search channel projection reconciliation cannot start during server shutdown"
                .to_string(),
        ));
    }
    if published_worker_running::<ProductChannelProjectionWorkerHandle>(
        ctx,
        "Product Search channel projection reconciliation",
        ProductChannelProjectionWorkerHandle::is_finished,
    )? {
        return Ok(());
    }

    let Some(extensions) =
        ctx.shared_get::<std::sync::Arc<rustok_core::ModuleRuntimeExtensions>>()
    else {
        return Ok(());
    };
    let Some(registry) =
        rustok_search::search_projection_source_registry_from_extensions(&extensions)
    else {
        return Ok(());
    };
    let Some(source) = registry.build_with_extensions("commerce", ctx.db_clone(), &extensions)
    else {
        return Ok(());
    };
    if !source.is_available() {
        return Err(Error::Message(
            "Product Search channel reconciliation has no available Product owner runtime"
                .to_string(),
        ));
    }

    let reconciler = ProductChannelProjectionReconciler::new(ctx.db_clone(), source);
    if !reconciler.supports_background_reconciliation() {
        tracing::info!(
            "Product Search channel projection reconciliation not started: PostgreSQL backend is required"
        );
        return Ok(());
    }

    let stop_rx = stop.subscribe();

    let instance_id = PRODUCT_CHANNEL_REPAIR_WORKER_INSTANCE_IDS.fetch_add(1, Ordering::Relaxed);
    tracing::info!(
        instance_id,
        tenant_limit = DEFAULT_PRODUCT_CHANNEL_REPAIR_TENANT_LIMIT,
        "Starting Product Search channel projection reconciliation"
    );
    ctx.shared_insert(ProductChannelProjectionWorkerHandle {
        instance_id,
        _handle: tokio::spawn(product_channel_projection_reconciliation_loop(
            reconciler, stop_rx,
        )),
    });
    Ok(())
}

async fn product_channel_projection_reconciliation_loop(
    reconciler: ProductChannelProjectionReconciler,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        if *stop_rx.borrow() {
            tracing::info!("Product Search channel projection reconciliation stopped");
            return;
        }

        let wait = match reconciler
            .sweep_due(DEFAULT_PRODUCT_CHANNEL_REPAIR_TENANT_LIMIT)
            .await
        {
            Ok(report) if report.due_tenants == 0 => {
                tracing::info!("Product Search channel projection reconciliation completed");
                return;
            }
            Ok(report) => {
                tracing::info!(
                    due_tenants = report.due_tenants,
                    rebuilt_tenants = report.rebuilt_tenants,
                    "Product Search channel projection reconciliation batch completed"
                );
                PRODUCT_CHANNEL_REPAIR_BATCH_INTERVAL
            }
            Err(_error) => {
                tracing::warn!(
                    error_code = "product_search_channel_reconciliation_failed",
                    "Product Search channel projection reconciliation failed"
                );
                PRODUCT_CHANNEL_REPAIR_RETRY_INTERVAL
            }
        };

        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            changed = stop_rx.changed() => {
                if changed.is_err() || *stop_rx.borrow() {
                    tracing::info!(
                        "Product Search channel projection reconciliation received shutdown signal"
                    );
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::settings::{RuntimeHostMode, RustokSettings};

    fn worker_context() -> ServerRuntimeContext {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings)
    }

    #[tokio::test]
    async fn product_repair_does_not_start_without_product_owner() {
        let ctx = worker_context();
        let mut extensions = rustok_core::ModuleRuntimeExtensions::default();
        extensions.insert(rustok_search::SearchNativeProjectionScopes::default());
        ctx.shared_insert(std::sync::Arc::new(extensions));

        start_product_channel_projection_reconciliation_if_ready(&ctx).unwrap();
        assert!(!ctx.shared_contains::<ProductChannelProjectionWorkerHandle>());
    }

    #[tokio::test]
    async fn direct_projection_repair_start_rejects_stopping_runtime() {
        let ctx = worker_context();
        StopHandle::ensure(&ctx).stop().await;

        let err = start_product_channel_projection_reconciliation_if_ready(&ctx)
            .expect_err("a stopped runtime cannot publish a new worker");
        assert!(err.to_string().contains("shutdown"));
        assert!(!ctx.shared_contains::<ProductChannelProjectionWorkerHandle>());
    }

    #[tokio::test]
    async fn a_dead_projection_repair_worker_is_not_reported_as_running() {
        let ctx = worker_context();
        // An exited handle is still preserved in the runtime registry until
        // shutdown; a repeated initializer must not silently return success.
        let task = tokio::spawn(async {});
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
        ctx.shared_insert(ProductChannelProjectionWorkerHandle {
            instance_id: 1,
            _handle: task,
        });

        let err = start_product_channel_projection_reconciliation_if_ready(&ctx)
            .expect_err("dead durable worker is not successful bootstrap");
        assert!(err.to_string().contains("has terminated"));
        assert!(ctx.shared_contains::<ProductChannelProjectionWorkerHandle>());
    }
}
