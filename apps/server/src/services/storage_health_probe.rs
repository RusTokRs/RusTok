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
        state.created_at,
        state.object_id,
        "probe",
    )
    .map(ObjectKey::into_path)
    .map_err(|_| "storage health probe could not be constructed".to_string())
}

/// Resolve the live storage capability from the runtime for both health transports.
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
    let operation = async move { probe_storage_io(&storage, &probe).await };
    run_owned_storage_probe(&state, &stop, operation, move |healthy| {
        rustok_telemetry::metrics::update_storage_health(driver, healthy);
    })
    .await
}

async fn probe_storage_io(
    storage: &StorageRuntime,
    probe: &object_store::path::Path,
) -> std::result::Result<(), String> {
    // Use a new payload on the reused key so a stale read cannot prove that
    // this write was readable.
    let expected = bytes::Bytes::copy_from_slice(Uuid::new_v4().as_bytes());
    let deadline = tokio::time::Instant::now() + STORAGE_PROBE_IO_TIMEOUT;
    let round_trip = async {
        tokio::time::timeout_at(
            deadline,
            storage.objects.put_opts(
                probe,
                expected.clone().into(),
                storage.put_options("application/octet-stream"),
            ),
        )
        .await
        .map_err(|_| "storage health probe write timed out")?
        .map_err(|_| "storage health probe write failed")?;

        tokio::time::timeout_at(
            deadline,
            verify_storage_probe_read(storage, probe, &expected),
        )
        .await
        .map_err(|_| "storage health probe read timed out")?
    }
    .await;

    // A failed or timed-out write may have created an object, and a failed
    // read does not remove it. Reserve a separate cleanup budget in all cases.
    let cleanup = tokio::time::timeout(STORAGE_PROBE_IO_TIMEOUT, async {
        match storage.objects.delete(probe).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => {}
            Err(error) => return Err(error),
        }
        // A successful delete response alone does not prove the object is gone.
        match storage.objects.head(probe).await {
            Err(object_store::Error::NotFound { .. }) => Ok(true),
            Ok(_) => Ok(false),
            Err(error) => Err(error),
        }
    })
    .await;
    if !matches!(cleanup, Ok(Ok(true))) {
        if let Err(reason) = round_trip {
            tracing::warn!(
                error_code = "storage_health_probe_cleanup_after_failure",
                reason,
                "Storage health probe cleanup did not complete"
            );
        } else {
            return Err("storage health probe cleanup failed".to_string());
        }
    }
    round_trip.map_err(str::to_owned)
}

async fn verify_storage_probe_read(
    storage: &StorageRuntime,
    probe: &object_store::path::Path,
    expected: &[u8],
) -> std::result::Result<(), &'static str> {
    const READ_FAILED: &str = "storage health probe read failed";
    const UNEXPECTED_CONTENT: &str = "storage health probe returned unexpected content";

    let object = storage.objects.get(probe).await.map_err(|_| READ_FAILED)?;
    if object.meta.size != expected.len() as u64 {
        return Err(UNEXPECTED_CONTENT);
    }
    let bytes = object.bytes().await.map_err(|_| READ_FAILED)?;
    if bytes.as_ref() != expected {
        return Err(UNEXPECTED_CONTENT);
    }
    Ok(())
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
    // gives the bounded task ownership until the round trip and cleanup finish.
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

    #[tokio::test]
    async fn storage_probe_cleans_up_after_the_read_body_times_out() {
        use object_store::throttle::{ThrottleConfig, ThrottledStore};

        let ctx =
            ServerRuntimeContext::new(DatabaseConnection::default(), RustokSettings::default());
        let mut storage = StorageRuntime::in_memory();
        let backend = Arc::clone(&storage.objects);
        let throttled = Arc::new(ThrottledStore::new(
            Arc::clone(&backend),
            ThrottleConfig {
                wait_get_per_byte: STORAGE_PROBE_IO_TIMEOUT,
                ..ThrottleConfig::default()
            },
        ));
        storage.objects = throttled.clone();
        let key = storage_health_probe_key(&storage_health_probe_state(&ctx)).unwrap();

        let error = probe_storage_backend(&ctx, &storage).await.unwrap_err();
        assert_eq!(error, "storage health probe read timed out");
        assert!(matches!(
            backend.head(&key).await,
            Err(object_store::Error::NotFound { .. })
        ));

        throttled.config_mut(|config| config.wait_get_per_byte = Duration::ZERO);
        probe_storage_backend(&ctx, &storage).await.unwrap();
        assert!(matches!(
            backend.head(&key).await,
            Err(object_store::Error::NotFound { .. })
        ));
    }

    #[tokio::test]
    async fn storage_probe_rejects_stale_bytes_of_the_expected_length() {
        let storage = StorageRuntime::in_memory();
        let key = object_store::path::Path::from("stale-probe");
        storage
            .objects
            .put(&key, bytes::Bytes::from_static(b"old").into())
            .await
            .unwrap();

        assert_eq!(
            verify_storage_probe_read(&storage, &key, b"new").await,
            Err("storage health probe returned unexpected content")
        );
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
