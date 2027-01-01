use std::env;
use std::time::Duration;

use rustok_iggy_connector_ports::{
    ConsumerPoisonReceiptError, ConsumerPoisonReceiptSummary, SharedConsumerPoisonInspectionPort,
};
use rustok_social_graph::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
use rustok_telemetry::{consumer_poison_metrics, runtime_consumer_metrics};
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

const POLL_ENV: &str = "RUSTOK_SOCIAL_GRAPH_INDEX_POISON_POLL_MS";
const DEFAULT_POLL_MS: u64 = 5_000;
const MAX_POLL_MS: u64 = 300_000;
const INSPECTION_TIMEOUT: Duration = Duration::from_secs(10);
const METRICS_CONSUMER: &str = "social_graph_index";
const STAGE_POISON_SNAPSHOT: &str = "poison_receipt_snapshot";
const CONFIGURATION_ERROR: &str = "iggy.connector.poison_inspection_configuration_invalid";

struct SocialGraphPoisonObserverStartupReservation;

pub struct SocialGraphIndexPoisonObserverHandle {
    handle: JoinHandle<()>,
}

impl SocialGraphIndexPoisonObserverHandle {
    pub fn is_ready(&self) -> bool {
        !self.handle.is_finished()
    }

    pub(crate) fn into_task(self) -> JoinHandle<()> {
        self.handle
    }
}

/// Starts a count-only observer for connector-owned neutral poison receipts.
///
/// The observer reads one aggregate row for the fixed Social Graph Index consumer group. It never
/// claims, releases, publishes, acknowledges, repairs, retains, or deletes a receipt and never
/// exposes delivery identifiers, source coordinates, payloads, error classifications, publisher
/// identities, or timestamps as metric labels.
pub async fn start_social_graph_index_poison_observer_if_enabled(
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
    if published_worker_running::<SocialGraphIndexPoisonObserverHandle>(
        ctx,
        "Social Graph Index poison observer",
        |observer| !observer.is_ready(),
    )? {
        return Ok(());
    }
    if !social_graph_index_consumer_enabled()? {
        return Ok(());
    }
    ctx.require_worker_owner("social_graph", "Social Graph Index poison observer")?;

    let stop = StopHandle::ensure(ctx);
    if stop.is_stopping() {
        return Err(Error::Message(
            "Social Graph Index poison observer cannot start during shutdown".to_string(),
        ));
    }
    let Some(reservation) =
        ServerRuntimeStartReservation::try_claim(ctx, SocialGraphPoisonObserverStartupReservation)
    else {
        if published_worker_running::<SocialGraphIndexPoisonObserverHandle>(
            ctx,
            "Social Graph Index poison observer",
            |observer| !observer.is_ready(),
        )? {
            return Ok(());
        }
        return Err(Error::Message(
            "Social Graph Index poison observer startup is already in progress; retry".to_string(),
        ));
    };
    if published_worker_running::<SocialGraphIndexPoisonObserverHandle>(
        ctx,
        "Social Graph Index poison observer",
        |observer| !observer.is_ready(),
    )? {
        return Ok(());
    }

    if let Err(error) = consumer_poison_metrics::ensure_registered() {
        tracing::debug!(
            worker = METRICS_CONSUMER,
            error = %error,
            "Consumer poison metrics are unavailable"
        );
    }

    let poll = match poison_poll_interval() {
        Ok(poll) => poll,
        Err(_) => {
            consumer_poison_metrics::record_unavailable(METRICS_CONSUMER);
            runtime_consumer_metrics::record_failure(
                METRICS_CONSUMER,
                STAGE_POISON_SNAPSHOT,
                CONFIGURATION_ERROR,
            );
            tracing::warn!(
                worker = METRICS_CONSUMER,
                error_code = CONFIGURATION_ERROR,
                "Consumer poison observer configuration is invalid; projection remains active"
            );
            return Ok(());
        }
    };

    if stop.is_stopping() {
        return Err(Error::Message(
            "Social Graph Index poison observer startup interrupted by shutdown".to_string(),
        ));
    }
    let stop_rx = stop.subscribe();
    let Some(inspector) = ctx.shared_get::<SharedConsumerPoisonInspectionPort>() else {
        consumer_poison_metrics::record_unavailable(METRICS_CONSUMER);
        runtime_consumer_metrics::record_failure(
            METRICS_CONSUMER,
            STAGE_POISON_SNAPSHOT,
            CONFIGURATION_ERROR,
        );
        tracing::warn!(
            worker = METRICS_CONSUMER,
            error_code = CONFIGURATION_ERROR,
            "Selected poison inspection unavailable; projection remains active"
        );
        return Ok(());
    };

    tracing::info!(
        worker = METRICS_CONSUMER,
        poll_ms = duration_millis(poll),
        consumer_group = SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
        "Starting count-only Social Graph Index poison receipt observer"
    );
    ctx.shared_insert(SocialGraphIndexPoisonObserverHandle {
        handle: tokio::spawn(poison_observer_loop(inspector, poll, stop_rx)),
    });
    reservation.commit();
    Ok(())
}

async fn poison_observer_loop(
    inspector: SharedConsumerPoisonInspectionPort,
    poll: Duration,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            consumer_poison_metrics::record_unavailable(METRICS_CONSUMER);
            return;
        }

        let summary = match tokio::time::timeout(
            INSPECTION_TIMEOUT,
            inspector.summarize(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP),
        )
        .await
        {
            Ok(result) => result.and_then(|summary| {
                summary.validate_for(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP)?;
                Ok(summary)
            }),
            Err(_) => Err(ConsumerPoisonReceiptError::Storage(
                "poison inspection deadline exceeded".into(),
            )),
        };
        if !may_admit_next_worker_operation(&stop_rx) {
            consumer_poison_metrics::record_unavailable(METRICS_CONSUMER);
            return;
        }
        match summary {
            Ok(summary) => record_summary(&summary),
            Err(error) => {
                consumer_poison_metrics::record_unavailable(METRICS_CONSUMER);
                runtime_consumer_metrics::record_failure(
                    METRICS_CONSUMER,
                    STAGE_POISON_SNAPSHOT,
                    error.stable_code(),
                );
                tracing::warn!(
                    worker = METRICS_CONSUMER,
                    error_code = error.stable_code(),
                    "Count-only poison receipt snapshot failed; projection remains active"
                );
            }
        }

        if wait_for_worker_retry_or_stop(poll, &mut stop_rx).await {
            consumer_poison_metrics::record_unavailable(METRICS_CONSUMER);
            return;
        }
    }
}

fn record_summary(summary: &ConsumerPoisonReceiptSummary) {
    consumer_poison_metrics::record_snapshot(
        METRICS_CONSUMER,
        summary.total(),
        summary.reserved(),
        summary.publishing(),
        summary.expired_publishing(),
        summary.published(),
        summary.acknowledged(),
    );
    tracing::debug!(
        worker = METRICS_CONSUMER,
        total = summary.total(),
        reserved = summary.reserved(),
        publishing = summary.publishing(),
        expired_publishing = summary.expired_publishing(),
        published = summary.published(),
        acknowledged = summary.acknowledged(),
        "Recorded count-only neutral poison receipt snapshot"
    );
}

fn poison_poll_interval() -> Result<Duration> {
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
        ctx.shared_insert(SocialGraphIndexPoisonObserverHandle { handle: task });

        assert!(
            published_worker_running::<SocialGraphIndexPoisonObserverHandle>(
                &ctx,
                "Social Graph Index poison observer",
                |observer| !observer.is_ready(),
            )
            .is_err()
        );
        // The failed worker remains registered for host shutdown accounting;
        // a repeated starter must not publish a replacement behind its back.
        assert!(ctx.shared_contains::<SocialGraphIndexPoisonObserverHandle>());
        assert!(
            start_social_graph_index_poison_observer_if_enabled(&ctx)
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
            SocialGraphPoisonObserverStartupReservation,
        )
        .expect("first starter owns observer reservation");
        assert!(
            ServerRuntimeStartReservation::try_claim(
                &ctx,
                SocialGraphPoisonObserverStartupReservation,
            )
            .is_none(),
            "a contending startup must not replace the observer JoinHandle"
        );
        drop(winner);
        assert!(
            ServerRuntimeStartReservation::try_claim(
                &ctx,
                SocialGraphPoisonObserverStartupReservation,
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
