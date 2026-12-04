use std::{future::Future, sync::Arc, time::Duration};

use chrono::{DateTime, Utc};
use object_store::ObjectStoreExt;
use rustok_storage::{ObjectKey, ObjectScope, ObjectZone, StorageRuntime};
use uuid::Uuid;

use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop};

const STORAGE_PROBE_IO_TIMEOUT: Duration = Duration::from_secs(2);
const STORAGE_PROBE_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct StorageHealthProbeState {
    object_id: Uuid,
    created_at: DateTime<Utc>,
    operation_lock: Arc<tokio::sync::Mutex<()>>,
}

impl StorageHealthProbeState {
    fn new() -> Self {
        Self {
            object_id: Uuid::new_v4(),
            created_at: Utc::now(),
            operation_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }
}

fn storage_health_probe_state(ctx: &ServerRuntimeContext) -> StorageHealthProbeState {
    ctx.shared_get_or_insert_with(StorageHealthProbeState::new)
}

fn storage_health_probe_key(
    state: &StorageHealthProbeState,
) -> std::result::Result<object_store::path::Path, String> {
    ObjectKey::chronological(
        "platform-health",
        ObjectZone::Staging,
        ObjectScope::Platform,
        state.created_at.clone(),
        state.object_id,
        "probe",
    )
    .map(ObjectKey::into_path)
    .map_err(|_| "storage health probe could not be constructed".to_string())
}

/// Resolve the live storage capability from the runtime for both health transports.
#[cfg(feature = "mod-media")]
pub(crate) async fn check_storage_backend(
    ctx: &ServerRuntimeContext,
) -> std::result::Result<(), String> {
    let Some(storage) = ctx.shared_get::<StorageRuntime>() else {
        return Err("storage runtime is not configured".to_string());
    };
    probe_storage_backend(ctx, &storage).await
}

/// Probe the configured object store with one stable, runtime-owned staging key.
/// Dropping an HTTP/GraphQL waiter must not cancel the probe's cleanup or let
/// another caller take the key before the admitted operation finishes.
async fn probe_storage_backend(
    ctx: &ServerRuntimeContext,
    storage: &StorageRuntime,
) -> std::result::Result<(), String> {
    let state = storage_health_probe_state(ctx);
    let probe = storage_health_probe_key(&state)?;
    let storage = storage.clone();
    let driver = storage.kind.as_str();
    let stop = StopHandle::ensure(ctx);
    let operation = async move {
        let data = bytes::Bytes::from_static(b"ok");
        let write = tokio::time::timeout(
            STORAGE_PROBE_IO_TIMEOUT,
            storage
                .objects
                .put_opts(&probe, data.into(), storage.put_options("text/plain")),
        )
        .await;
        // Both a reported error and a timeout can leave an object behind.
        // Reuse the key on the next probe even if this cleanup also fails.
        let cleanup =
            tokio::time::timeout(STORAGE_PROBE_IO_TIMEOUT, storage.objects.delete(&probe)).await;
        if !matches!(write, Ok(Ok(_))) {
            if !matches!(cleanup, Ok(Ok(()))) {
                tracing::warn!(
                    error_code = "storage_health_probe_ambiguous_write_cleanup_failed",
                    "Storage health probe cleanup after an ambiguous write failure did not complete"
                );
            }
            return Err("storage health probe write failed".to_string());
        }
        if !matches!(cleanup, Ok(Ok(()))) {
            return Err("storage health probe cleanup failed".to_string());
        }
        Ok(())
    };
    run_owned_storage_probe(&state, &stop, operation, move |healthy| {
        rustok_telemetry::metrics::update_storage_health(driver, healthy);
    })
    .await
}

async fn run_owned_storage_probe(
    state: &StorageHealthProbeState,
    stop: &StopHandle,
    operation: impl Future<Output = std::result::Result<(), String>> + Send + 'static,
    record_backend_health: impl FnOnce(bool) + Send + 'static,
) -> std::result::Result<(), String> {
    let guard = tokio::time::timeout(
        STORAGE_PROBE_IO_TIMEOUT,
        await_worker_startup_or_stop(stop, Arc::clone(&state.operation_lock).lock_owned()),
    )
    .await
    .map_err(|_| "storage health probe admission timed out".to_string())?
    .ok_or_else(|| "storage health probe unavailable during shutdown".to_string())?;

    // A cancelled caller drops only its join handle. The retained guard
    // gives the bounded task ownership until the write and cleanup finish.
    tokio::spawn(async move {
        let _guard = guard;
        let result = operation.await;
        // Publish in probe order, before admitting another observation. A
        // caller timeout, cancellation or admission failure is not an I/O sample.
        record_backend_health(result.is_ok());
        result
    })
    .await
    .map_err(|_| "storage health probe task failed".to_string())?
}

/// Called after closing runtime admission. The same lock covers any probe
/// admitted before stop, including one whose HTTP/GraphQL waiter was dropped.
pub(crate) async fn drain_storage_health_probe(ctx: &ServerRuntimeContext) -> bool {
    let Some(state) = ctx.shared_get::<StorageHealthProbeState>() else {
        return true;
    };
    tokio::time::timeout(
        STORAGE_PROBE_DRAIN_TIMEOUT,
        state.operation_lock.lock_owned(),
    )
    .await
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::settings::RustokSettings;
    use sea_orm::DatabaseConnection;

    #[tokio::test]
    async fn cancelled_probe_waiter_leaves_ownership_until_cleanup_finishes() {
        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let state = storage_health_probe_state(&ctx);
        let stop = StopHandle::ensure(&ctx);
        let (started, admitted) = tokio::sync::oneshot::channel::<()>();
        let (finish, cleanup) = tokio::sync::oneshot::channel::<()>();
        let (reported, mut observed) = tokio::sync::oneshot::channel::<bool>();
        let mut waiter = Box::pin(run_owned_storage_probe(
            &state,
            &stop,
            async move {
                started.send(()).expect("probe task retains ownership");
                cleanup.await.expect("finish staged cleanup");
                Err("storage unavailable".to_string())
            },
            move |healthy| {
                reported
                    .send(healthy)
                    .expect("observer has not been dropped");
            },
        ));
        assert!(futures_util::poll!(&mut waiter).is_pending());
        admitted.await.expect("owner task started");
        drop(waiter);
        assert!(state.operation_lock.try_lock().is_err());

        stop.stop().await;
        let mut draining = Box::pin(drain_storage_health_probe(&ctx));
        assert!(futures_util::poll!(&mut draining).is_pending());
        finish
            .send(())
            .expect("cleanup survived caller cancellation");
        assert!(draining.await);
        assert!(
            !observed
                .try_recv()
                .expect("failed I/O was reported before drain")
        );

        let rejected = run_owned_storage_probe(
            &state,
            &stop,
            async { panic!("no storage probe may begin after shutdown") },
            |_| panic!("a rejected probe must not change backend health"),
        )
        .await;
        assert!(rejected.is_err());
    }

    #[test]
    fn probe_identity_is_unique_per_runtime_and_shared_by_clones() {
        let first_context =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let first = storage_health_probe_state(&first_context);
        let first_clone = storage_health_probe_state(&first_context.clone());

        assert!(!first.object_id.is_nil());
        assert_eq!(first.object_id, first_clone.object_id);
        assert!(Arc::ptr_eq(
            &first.operation_lock,
            &first_clone.operation_lock
        ));

        let second_context =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let second = storage_health_probe_state(&second_context);
        assert_ne!(first.object_id, second.object_id);
        assert_ne!(
            storage_health_probe_key(&first).expect("first probe key is valid"),
            storage_health_probe_key(&second).expect("second probe key is valid")
        );
    }
}
