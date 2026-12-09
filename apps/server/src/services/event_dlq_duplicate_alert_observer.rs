//! Host-owned registration and shutdown supervision for the Events observer.
use std::sync::Arc;

use rustok_events_module::event_dlq_duplicate_alert_observer::start;
pub use rustok_events_module::event_dlq_duplicate_alert_observer::{
    EventDlqDuplicateAlertObserverHandle, EventDlqDuplicateAlertObserverMode,
};
use rustok_iggy::IggyTransport;

use crate::services::app_lifecycle::{EventDlqObserverInitializationLock, StopHandle};
use crate::services::event_transport_factory::EventRuntime;
use crate::services::server_runtime_context::ServerRuntimeContext;

pub async fn start_event_dlq_duplicate_alert_observer(ctx: &ServerRuntimeContext) {
    register_observer(ctx, |stop| {
        let runtime = ctx.shared_get::<Arc<EventRuntime>>();
        start(
            runtime.as_deref(),
            || ctx.shared_get::<Arc<IggyTransport>>(),
            stop,
        )
    });
}

fn register_observer(
    ctx: &ServerRuntimeContext,
    start: impl FnOnce(tokio::sync::watch::Receiver<bool>) -> EventDlqDuplicateAlertObserverHandle,
) {
    if !ctx.settings().runtime.runs_background_workers() {
        return;
    }
    let initialization = EventDlqObserverInitializationLock::ensure(ctx);
    let _initialization_guard = initialization
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // No await points are admitted under the mutex; shutdown acquires it
    // before taking the scanner and companion JoinHandles.
    let stop = StopHandle::ensure(ctx);
    if stop.is_stopping() {
        tracing::warn!(
            error_code = "event_dlq_duplicate_alert_start_stopping",
            "Physical DLQ observer will not start after shutdown"
        );
        return;
    }
    if let Some(exited) = ctx.shared_map::<EventDlqDuplicateAlertObserverHandle, _>(
        EventDlqDuplicateAlertObserverHandle::is_finished,
    ) {
        if exited {
            tracing::error!(
                error_code = "event_dlq_duplicate_alert_task_exited",
                "Physical DLQ observer exited; keep its task handle for shutdown accounting"
            );
        }
        return;
    }

    ctx.shared_insert(start(stop.subscribe()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::settings::RustokSettings;

    #[tokio::test]
    async fn registered_dlq_observer_is_not_replaced_by_repeat_startup() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        register_observer(&ctx, |stop| start(None, || None, stop));
        assert!(ctx.shared_contains::<EventDlqDuplicateAlertObserverHandle>());
        register_observer(&ctx, |_| panic!("existing observer must remain supervised"));
    }

    #[tokio::test]
    async fn dlq_scan_does_not_register_after_shutdown() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        StopHandle::ensure(&ctx).stop().await;
        start_event_dlq_duplicate_alert_observer(&ctx).await;
        assert!(!ctx.shared_contains::<EventDlqDuplicateAlertObserverHandle>());
    }
}
