//! Host registration, projection task supervision and shutdown accounting.
use crate::services::app_lifecycle::{EventDlqObserverInitializationLock, StopHandle};
use crate::services::event_dlq_duplicate_alert_observer::EventDlqDuplicateAlertObserverHandle;
use crate::services::server_runtime_context::ServerRuntimeContext;
use rustok_events_module::event_dlq_duplicate_alert_observability::EventDlqDuplicateAlertProjection;
pub use rustok_events_module::event_dlq_duplicate_alert_observability::{
    EventDlqDuplicateAlertHealthSnapshot, EventDlqDuplicateAlertHealthState,
    EventDlqDuplicateAlertObservabilityScanMode,
};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::task::JoinHandle;

const PROJECTION_INTERVAL: Duration = Duration::from_secs(1);

pub struct EventDlqDuplicateAlertObservabilityHandle {
    snapshot: Arc<RwLock<EventDlqDuplicateAlertHealthSnapshot>>,
    task: Option<JoinHandle<()>>,
}

impl EventDlqDuplicateAlertObservabilityHandle {
    pub fn current(&self) -> EventDlqDuplicateAlertHealthSnapshot {
        *self
            .snapshot
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn is_finished(&self) -> bool {
        self.task.as_ref().is_some_and(JoinHandle::is_finished)
    }

    pub(crate) fn take_task(&mut self) -> Option<JoinHandle<()>> {
        self.task.take()
    }
}

/// Starts a read-only companion that projects the existing observer handle.
///
/// This does not alter observer configuration, scanning, retry, cursor state, event delivery,
/// readiness, liveness, or Profiles authorization.
pub fn start_event_dlq_duplicate_alert_observability(ctx: &ServerRuntimeContext) {
    let initialization = EventDlqObserverInitializationLock::ensure(ctx);
    let _initialization_guard = initialization
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let stop = StopHandle::ensure(ctx);
    if stop.is_stopping() {
        tracing::warn!(
            error_code = "event_dlq_duplicate_alert_observability_start_stopping",
            "DLQ alert observability will not start after shutdown"
        );
        return;
    }
    if let Some(exited) = ctx.shared_map::<EventDlqDuplicateAlertObservabilityHandle, _>(
        EventDlqDuplicateAlertObservabilityHandle::is_finished,
    ) {
        if exited {
            tracing::error!(
                error_code = "event_dlq_duplicate_alert_observability_task_exited",
                "DLQ alert observability task exited; retain its shutdown handle"
            );
        }
        return;
    }

    let initial = collect_projection(ctx);
    initial.record_transition(None);
    let shared = Arc::new(RwLock::new(initial.health()));

    if !initial.should_monitor() || !ctx.settings().runtime.runs_background_workers() {
        ctx.shared_insert(EventDlqDuplicateAlertObservabilityHandle {
            snapshot: shared,
            task: None,
        });
        return;
    }

    let mut stop_rx = stop.subscribe();
    let runtime_ctx = ctx.clone();
    let task_snapshot = shared.clone();
    let task = tokio::spawn(async move {
        let mut previous = initial;
        loop {
            if wait_or_stop(PROJECTION_INTERVAL, &mut stop_rx).await {
                let stopped = previous.stopped();
                stopped.record_transition(Some(previous));
                *task_snapshot
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = stopped.health();
                return;
            }

            let current = collect_projection(&runtime_ctx);
            if current != previous {
                current.record_transition(Some(previous));
                *task_snapshot
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = current.health();
                previous = current;
            }
        }
    });

    ctx.shared_insert(EventDlqDuplicateAlertObservabilityHandle {
        snapshot: shared,
        task: Some(task),
    });
}

fn collect_projection(ctx: &ServerRuntimeContext) -> EventDlqDuplicateAlertProjection {
    ctx.shared_map::<EventDlqDuplicateAlertObserverHandle, _>(
        EventDlqDuplicateAlertProjection::from_observer,
    )
    .unwrap_or_else(EventDlqDuplicateAlertProjection::unavailable)
}

async fn wait_or_stop(delay: Duration, stop_rx: &mut tokio::sync::watch::Receiver<bool>) -> bool {
    if *stop_rx.borrow() {
        return true;
    }
    tokio::select! {
        _ = tokio::time::sleep(delay) => false,
        changed = stop_rx.changed() => changed.is_err() || *stop_rx.borrow(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn companion_does_not_wait_for_a_second_stop_notification() {
        let (_sender, mut receiver) = tokio::sync::watch::channel(true);
        assert!(
            tokio::time::timeout(
                Duration::from_millis(100),
                wait_or_stop(Duration::from_secs(60), &mut receiver)
            )
            .await
            .unwrap()
        );
    }

    #[tokio::test]
    async fn exited_observability_task_is_not_overwritten() {
        use crate::common::settings::RustokSettings;

        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let task = tokio::spawn(async {});
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
        let initial = EventDlqDuplicateAlertProjection::unavailable();
        ctx.shared_insert(EventDlqDuplicateAlertObservabilityHandle {
            snapshot: Arc::new(RwLock::new(initial.health())),
            task: Some(task),
        });
        start_event_dlq_duplicate_alert_observability(&ctx);
        assert_eq!(
            ctx.shared_map::<EventDlqDuplicateAlertObservabilityHandle, _>(
                EventDlqDuplicateAlertObservabilityHandle::is_finished,
            ),
            Some(true),
            "a finished projection task cannot become silently detached"
        );
    }

    #[tokio::test]
    async fn observability_does_not_publish_handle_after_shutdown() {
        use crate::common::settings::RustokSettings;

        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        StopHandle::ensure(&ctx).stop().await;
        start_event_dlq_duplicate_alert_observability(&ctx);
        assert!(!ctx.shared_contains::<EventDlqDuplicateAlertObservabilityHandle>());
    }
}
