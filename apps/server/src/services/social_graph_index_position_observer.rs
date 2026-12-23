use std::env;
use std::sync::Arc;
use std::time::Duration;

use rustok_events_module::{EventRuntime, IggyConsumerRuntime};
use rustok_social_graph::index_consumer::{
    SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_TOPIC,
};
use rustok_telemetry::runtime_consumer_metrics;
use tokio::task::JoinHandle;

use crate::error::{Error, Result};
use crate::services::app_lifecycle::{SocialGraphObserverInitializationLock, StopHandle};
use crate::services::server_runtime_context::{
    ServerRuntimeContext, ServerRuntimeStartReservation, published_worker_running,
};
use crate::services::social_graph_index_worker::social_graph_index_consumer_enabled;
use crate::services::stop_handle::{
    may_admit_next_worker_operation, wait_for_worker_retry_or_stop,
};

const POLL_ENV: &str = "RUSTOK_SOCIAL_GRAPH_INDEX_POSITION_POLL_MS";
const DEFAULT_POLL_MS: u64 = 5_000;
const MAX_POLL_MS: u64 = 300_000;
const METRICS_CONSUMER: &str = "social_graph_index";
const STAGE_POSITION_SNAPSHOT: &str = "position_snapshot";
const POSITION_CONFIG_ERROR: &str = "iggy.consumer_position.configuration_invalid";

struct SocialGraphPositionObserverStartupReservation;

pub struct SocialGraphIndexPositionObserverHandle {
    _handle: JoinHandle<()>,
}

impl SocialGraphIndexPositionObserverHandle {
    pub fn is_finished(&self) -> bool {
        self._handle.is_finished()
    }

    pub(crate) fn into_task(self) -> JoinHandle<()> {
        self._handle
    }
}

/// Starts a read-only position observer for the explicitly enabled durable consumer.
///
/// The task creates a second SDK client connection to the already-running Iggy endpoint. It never
/// constructs or shuts down an `IggyTransport`, never starts a bundled broker process, and never
/// mutates consumer offsets. Observation failures affect metrics only and do not stop projection.
pub async fn start_social_graph_index_position_observer_if_enabled(
    ctx: &ServerRuntimeContext,
) -> Result<()> {
    if !ctx.settings().runtime.runs_background_workers() {
        return Ok(());
    }
    // The shutdown drain takes this exact lock before snapshotting both
    // observers. Hold it across liveness checks and final handle publication,
    // including direct starters outside router bootstrap.
    let initialization = SocialGraphObserverInitializationLock::ensure(ctx);
    let _initialization_guard = initialization.0.lock().await;
    if published_worker_running::<SocialGraphIndexPositionObserverHandle>(
        ctx,
        "Social Graph Index position observer",
        SocialGraphIndexPositionObserverHandle::is_finished,
    )? {
        return Ok(());
    }
    if !social_graph_index_consumer_enabled()? {
        return Ok(());
    }
    ctx.require_worker_owner("social_graph", "Social Graph Index position observer")?;

    let stop = StopHandle::ensure(ctx);
    if stop.is_stopping() {
        return Err(Error::Message(
            "Social Graph Index position observer cannot start during shutdown".to_string(),
        ));
    }
    let Some(reservation) = ServerRuntimeStartReservation::try_claim(
        ctx,
        SocialGraphPositionObserverStartupReservation,
    ) else {
        if published_worker_running::<SocialGraphIndexPositionObserverHandle>(
            ctx,
            "Social Graph Index position observer",
            SocialGraphIndexPositionObserverHandle::is_finished,
        )? {
            return Ok(());
        }
        return Err(Error::Message(
            "Social Graph Index position observer startup is already in progress; retry"
                .to_string(),
        ));
    };
    if published_worker_running::<SocialGraphIndexPositionObserverHandle>(
        ctx,
        "Social Graph Index position observer",
        SocialGraphIndexPositionObserverHandle::is_finished,
    )? {
        return Ok(());
    }

    if let Err(error) = runtime_consumer_metrics::ensure_registered() {
        tracing::debug!(
            error = %error,
            worker = METRICS_CONSUMER,
            "Runtime consumer metrics are unavailable for position observation"
        );
    }

    let runtime = ctx
        .shared_get::<Arc<EventRuntime>>()
        .and_then(|runtime| runtime.iggy_consumer_runtime.clone())
        .ok_or_else(|| {
            Error::Message(
                "Social Graph Index position observer requires an admitted Events Iggy runtime"
                    .to_string(),
            )
        })?;
    let poll = match position_poll_interval() {
        Ok(poll) => poll,
        Err(error) => {
            record_position_unavailable();
            runtime_consumer_metrics::record_failure(
                METRICS_CONSUMER,
                STAGE_POSITION_SNAPSHOT,
                POSITION_CONFIG_ERROR,
            );
            tracing::warn!(
                worker = METRICS_CONSUMER,
                error = %error,
                "Consumer-position observer configuration is invalid; projection remains active"
            );
            return Ok(());
        }
    };

    if stop.is_stopping() {
        return Err(Error::Message(
            "Social Graph Index position observer startup interrupted by shutdown".to_string(),
        ));
    }
    let stop_rx = stop.subscribe();

    tracing::info!(
        worker = METRICS_CONSUMER,
        poll_ms = duration_millis(poll),
        consumer_group = SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
        topic = SOCIAL_GRAPH_INDEX_TOPIC,
        "Starting read-only Social Graph Index consumer-position observer"
    );
    ctx.shared_insert(SocialGraphIndexPositionObserverHandle {
        _handle: tokio::spawn(position_observer_loop(runtime, poll, stop_rx)),
    });
    reservation.commit();
    Ok(())
}

async fn position_observer_loop(
    runtime: IggyConsumerRuntime,
    poll: Duration,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    let mut observer = None;
    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            record_position_unavailable();
            return;
        }

        if observer.is_none() {
            match runtime
                .open_position_observer(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_TOPIC)
                .await
            {
                Ok(connected) => observer = Some(connected),
                Err(error) => {
                    record_position_unavailable();
                    runtime_consumer_metrics::record_failure(
                        METRICS_CONSUMER,
                        STAGE_POSITION_SNAPSHOT,
                        error.stable_code(),
                    );
                    tracing::warn!(
                        worker = METRICS_CONSUMER,
                        error_code = error.stable_code(),
                        error = %error,
                        "Consumer-position observer could not connect; projection remains active"
                    );
                }
            }
        }

        if !may_admit_next_worker_operation(&stop_rx) {
            record_position_unavailable();
            return;
        }
        let snapshot_result = match observer.as_ref() {
            Some(connected) => Some(connected.snapshot().await),
            None => None,
        };
        if !may_admit_next_worker_operation(&stop_rx) {
            record_position_unavailable();
            return;
        }
        if let Some(snapshot_result) = snapshot_result {
            match snapshot_result {
                Ok(snapshot) => {
                    let total_lag = snapshot.total_lag();
                    let max_lag = snapshot.max_lag();
                    runtime_consumer_metrics::record_position_snapshot(
                        METRICS_CONSUMER,
                        snapshot.captured_at_unix_seconds,
                        snapshot.partition_count(),
                        total_lag,
                        max_lag,
                    );
                    tracing::debug!(
                        worker = METRICS_CONSUMER,
                        partitions = snapshot.partition_count(),
                        complete = snapshot.is_complete(),
                        total_lag = ?total_lag,
                        max_lag = ?max_lag,
                        "Recorded partition-qualified Social Graph Index consumer position"
                    );
                }
                Err(error) => {
                    record_position_unavailable();
                    runtime_consumer_metrics::record_failure(
                        METRICS_CONSUMER,
                        STAGE_POSITION_SNAPSHOT,
                        error.stable_code(),
                    );
                    tracing::warn!(
                        worker = METRICS_CONSUMER,
                        error_code = error.stable_code(),
                        error = %error,
                        "Consumer-position snapshot failed; reconnecting observer without stopping projection"
                    );
                    observer = None;
                }
            }
        }

        if wait_for_worker_retry_or_stop(poll, &mut stop_rx).await {
            record_position_unavailable();
            return;
        }
    }
}

fn record_position_unavailable() {
    runtime_consumer_metrics::record_position_snapshot(METRICS_CONSUMER, 0, 0, None, None);
}

fn position_poll_interval() -> Result<Duration> {
    let value = match env::var(POLL_ENV) {
        Ok(value) => value
            .parse::<u64>()
            .map_err(|error| Error::Message(format!("{POLL_ENV} is invalid: {error}")))?,
        Err(env::VarError::NotPresent) => DEFAULT_POLL_MS,
        Err(error) => {
            return Err(Error::Message(format!(
                "failed to read {POLL_ENV}: {error}"
            )));
        }
    };
    if value == 0 || value > MAX_POLL_MS {
        return Err(Error::Message(format!(
            "{POLL_ENV} must be between 1 and {MAX_POLL_MS}"
        )));
    }
    Ok(Duration::from_millis(value))
}

fn duration_millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dead_observer_handle_cannot_report_successful_startup() {
        use crate::common::settings::RustokSettings;

        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let task = tokio::spawn(async {});
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
        ctx.shared_insert(SocialGraphIndexPositionObserverHandle { _handle: task });

        assert!(
            published_worker_running::<SocialGraphIndexPositionObserverHandle>(
                &ctx,
                "Social Graph Index position observer",
                SocialGraphIndexPositionObserverHandle::is_finished,
            )
            .is_err()
        );
        // The failed worker remains registered for host shutdown accounting;
        // a repeated starter must not publish a replacement behind its back.
        assert!(ctx.shared_contains::<SocialGraphIndexPositionObserverHandle>());
        assert!(
            start_social_graph_index_position_observer_if_enabled(&ctx)
                .await
                .is_err()
        );
    }

    #[test]
    fn observer_reservation_serializes_competing_starters() {
        use crate::common::settings::RustokSettings;

        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let winner = ServerRuntimeStartReservation::try_claim(
            &ctx,
            SocialGraphPositionObserverStartupReservation,
        )
        .expect("first starter owns observer reservation");
        assert!(
            ServerRuntimeStartReservation::try_claim(
                &ctx,
                SocialGraphPositionObserverStartupReservation,
            )
            .is_none(),
            "a contending startup must not replace the observer JoinHandle"
        );
        drop(winner);
        assert!(
            ServerRuntimeStartReservation::try_claim(
                &ctx,
                SocialGraphPositionObserverStartupReservation,
            )
            .is_some(),
            "an aborted startup releases the reservation"
        );
    }

    #[test]
    fn poll_interval_is_bounded() {
        assert_eq!(duration_millis(Duration::from_secs(5)), 5_000);
        assert_eq!(MAX_POLL_MS, 300_000);
    }
}
