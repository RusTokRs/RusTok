//! Prometheus projection of the admitted Outbox queue and relay.
use crate::outbox_relay_worker::RelayMetricsSnapshot;
use chrono::{DateTime, Utc};
use sea_orm::DatabaseConnection;

use crate::EventRuntime;

/// Route-specific diagnostics for the host's Prometheus scrape. An inactive
/// route contributes no series; an unavailable active queue reports NaN.
#[derive(Debug, Default)]
pub struct OutboxMetricsScrape {
    pub backlog_size: Option<u64>,
    pub payload: String,
}

impl EventRuntime {
    pub async fn scrape_outbox_metrics(&self, db: &DatabaseConnection) -> OutboxMetricsScrape {
        let Some(observer) = self.outbox_queue_observer(db) else {
            return OutboxMetricsScrape::default();
        };

        let (backlog_size, dlq_total, retries_total, pending_lag_seconds) =
            match observer.snapshot().await {
                Ok(snapshot) => (
                    u64::try_from(snapshot.pending_count).ok(),
                    u64::try_from(snapshot.failed_count).ok(),
                    Some(snapshot.retries_total),
                    Some(pending_event_lag_seconds(
                        snapshot.oldest_pending_at,
                        Utc::now(),
                    )),
                ),
                Err(_) => {
                    tracing::warn!("failed to collect outbox queue metrics");
                    (None, None, None, None)
                }
            };
        let mut payload = format_outbox_metrics_optional(
            backlog_size,
            dlq_total,
            retries_total,
            pending_lag_seconds,
        );
        let relay_metrics = self
            .relay_config
            .as_ref()
            .map(|config| config.metrics())
            .unwrap_or_default();
        payload.push_str(&format_outbox_relay_runtime_metrics(relay_metrics));
        OutboxMetricsScrape {
            backlog_size,
            payload,
        }
    }
}

fn pending_event_lag_seconds(
    oldest_pending_created_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> i64 {
    oldest_pending_created_at.map_or(0, |created_at| (now - created_at).num_seconds().max(0))
}

fn format_metric_u64(value: Option<u64>) -> String {
    value.map_or_else(|| "NaN".to_string(), |value| value.to_string())
}

fn format_metric_i64(value: Option<i64>) -> String {
    value.map_or_else(|| "NaN".to_string(), |value| value.to_string())
}

fn format_outbox_metrics_optional(
    backlog_size: Option<u64>,
    dlq_total: Option<u64>,
    retries_total: Option<i64>,
    pending_lag_seconds: Option<i64>,
) -> String {
    let status = if backlog_size.is_some()
        && dlq_total.is_some()
        && retries_total.is_some()
        && pending_lag_seconds.is_some()
    {
        1
    } else {
        0
    };
    format!(
        "rustok_outbox_metrics_collection_status {status}\nrustok_outbox_backlog_size {backlog_size}\nrustok_outbox_dlq_total {dlq_total}\nrustok_outbox_retries_total {retries_total}\nrustok_outbox_pending_lag_seconds {pending_lag_seconds}\n",
        backlog_size = format_metric_u64(backlog_size),
        dlq_total = format_metric_u64(dlq_total),
        retries_total = format_metric_i64(retries_total),
        pending_lag_seconds = format_metric_i64(pending_lag_seconds),
    )
}

#[cfg(test)]
fn format_outbox_metrics(
    backlog_size: u64,
    dlq_total: u64,
    retries_total: i64,
    pending_lag_seconds: i64,
) -> String {
    format_outbox_metrics_optional(
        Some(backlog_size),
        Some(dlq_total),
        Some(retries_total),
        Some(pending_lag_seconds),
    )
}

fn format_outbox_relay_runtime_metrics(snapshot: RelayMetricsSnapshot) -> String {
    format!(
        "rustok_outbox_relay_processed_total {processed_total}\n\
rustok_outbox_relay_success_total {success_total}\n\
rustok_outbox_relay_failure_total {failure_total}\n\
rustok_outbox_relay_retry_total {retry_total}\n\
rustok_outbox_relay_dlq_total {dlq_total}\n\
rustok_outbox_relay_latency_ms_total {latency_ms_total}\n\
rustok_outbox_relay_latency_samples {processed_total}\n",
        processed_total = snapshot.processed_total,
        success_total = snapshot.success_total,
        failure_total = snapshot.failure_total,
        retry_total = snapshot.retry_total,
        dlq_total = snapshot.dlq_total,
        latency_ms_total = snapshot.latency_ms_total,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use rustok_core::events::{EventTransport, MemoryTransport};
    use rustok_outbox_storage::OutboxTransport;
    use sea_orm::Database;
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    use crate::EventDeliveryProfile;

    fn runtime(
        profile: EventDeliveryProfile,
        transport: impl EventTransport + 'static,
    ) -> EventRuntime {
        EventRuntime {
            delivery_profile: profile,
            #[cfg(feature = "iggy-worker")]
            iggy_mode: None,
            #[cfg(feature = "iggy-worker")]
            iggy_consumer_runtime: None,
            transport: Arc::new(transport),
            listener_bus: MemoryTransport::with_capacity(8).event_bus(),
            relay_config: None,
            outbox_retention: None,
            owner_receipt_retention: None,
            channel_capacity: 8,
            relay_fallback_active: false,
        }
    }

    #[tokio::test]
    async fn scrape_distinguishes_inactive_missing_and_empty_queue() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        // Non-Outbox transport: do not advertise queue metrics even without
        // the SQL schema. Missing data for an active Outbox is different.
        let inactive = runtime(
            EventDeliveryProfile::Iggy,
            MemoryTransport::with_capacity(8),
        )
        .scrape_outbox_metrics(&db)
        .await;
        assert!(inactive.payload.is_empty());
        assert_eq!(inactive.backlog_size, None);

        let outbox = runtime(
            EventDeliveryProfile::Outbox,
            OutboxTransport::new(db.clone()),
        );
        let unavailable = outbox.scrape_outbox_metrics(&db).await;
        assert_eq!(unavailable.backlog_size, None);
        assert!(
            unavailable
                .payload
                .contains("rustok_outbox_metrics_collection_status 0\n")
        );
        assert!(
            unavailable
                .payload
                .contains("rustok_outbox_backlog_size NaN\n")
        );

        rustok_outbox_storage::SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let healthy = outbox.scrape_outbox_metrics(&db).await;
        assert_eq!(healthy.backlog_size, Some(0));
        assert!(
            healthy
                .payload
                .contains("rustok_outbox_metrics_collection_status 1\n")
        );
        assert!(healthy.payload.contains("rustok_outbox_backlog_size 0\n"));
        assert!(
            healthy
                .payload
                .contains("rustok_outbox_pending_lag_seconds 0\n")
        );
        assert_metric_line(&healthy.payload, "rustok_outbox_relay_processed_total");
    }

    fn assert_metric_line(payload: &str, metric_name: &str) {
        let has_exact_line = payload.lines().any(|line| {
            line.starts_with(metric_name) && line.as_bytes().get(metric_name.len()) == Some(&b' ')
        });
        assert!(
            has_exact_line,
            "metric line `{metric_name}` not found in payload: {payload}"
        );
    }

    fn assert_no_metric_line(payload: &str, metric_name: &str) {
        let has_exact_line = payload.lines().any(|line| {
            line.starts_with(metric_name) && line.as_bytes().get(metric_name.len()) == Some(&b' ')
        });
        assert!(
            !has_exact_line,
            "non-canonical metric line `{metric_name}` must not be published: {payload}"
        );
    }

    #[test]
    fn outbox_metrics_publish_only_canonical_names() {
        let payload = format_outbox_metrics(11, 2, 7, 42);

        assert_metric_line(&payload, "rustok_outbox_backlog_size");
        assert_metric_line(&payload, "rustok_outbox_dlq_total");
        assert_metric_line(&payload, "rustok_outbox_retries_total");
        assert_metric_line(&payload, "rustok_outbox_pending_lag_seconds");
        assert_no_metric_line(&payload, "outbox_backlog_size");
        assert_no_metric_line(&payload, "outbox_dlq_total");
        assert_no_metric_line(&payload, "outbox_retries_total");
        assert!(payload.contains("rustok_outbox_backlog_size 11"));
        assert!(payload.contains("rustok_outbox_dlq_total 2"));
        assert!(payload.contains("rustok_outbox_retries_total 7"));
        assert!(payload.contains("rustok_outbox_pending_lag_seconds 42"));
    }

    #[test]
    fn outbox_relay_runtime_metrics_include_throughput_and_latency_counters() {
        let payload = format_outbox_relay_runtime_metrics(RelayMetricsSnapshot {
            success_total: 8,
            failure_total: 2,
            retry_total: 3,
            dlq_total: 1,
            latency_ms_total: 250,
            processed_total: 10,
        });

        assert_metric_line(&payload, "rustok_outbox_relay_processed_total");
        assert_metric_line(&payload, "rustok_outbox_relay_success_total");
        assert_metric_line(&payload, "rustok_outbox_relay_failure_total");
        assert_metric_line(&payload, "rustok_outbox_relay_retry_total");
        assert_metric_line(&payload, "rustok_outbox_relay_dlq_total");
        assert_metric_line(&payload, "rustok_outbox_relay_latency_ms_total");
        assert_metric_line(&payload, "rustok_outbox_relay_latency_samples");
        assert!(payload.contains("rustok_outbox_relay_processed_total 10"));
        assert!(payload.contains("rustok_outbox_relay_latency_ms_total 250"));
    }

    #[test]
    fn metric_formatters_render_unknown_values_as_nan() {
        assert_eq!(super::format_metric_u64(None), "NaN");
        assert_eq!(super::format_metric_i64(None), "NaN");
    }

    #[test]
    fn empty_outbox_is_healthy_and_has_zero_pending_lag() {
        let now = chrono::Utc::now();
        assert_eq!(super::pending_event_lag_seconds(None, now), 0);
        assert_eq!(
            super::pending_event_lag_seconds(Some(now - chrono::Duration::seconds(12)), now),
            12
        );
        assert_eq!(
            super::pending_event_lag_seconds(Some(now + chrono::Duration::seconds(30)), now),
            0
        );
        let payload = super::format_outbox_metrics_optional(Some(0), Some(0), Some(0), Some(0));
        assert!(payload.contains("rustok_outbox_metrics_collection_status 1"));
        assert!(payload.contains("rustok_outbox_pending_lag_seconds 0"));
    }

    #[test]
    fn unavailable_outbox_metrics_are_explicit() {
        let payload = super::format_outbox_metrics_optional(Some(3), None, Some(2), None);
        assert!(payload.contains("rustok_outbox_metrics_collection_status 0"));
        assert!(payload.contains("rustok_outbox_backlog_size 3"));
        assert!(payload.contains("rustok_outbox_dlq_total NaN"));
        assert!(payload.contains("rustok_outbox_pending_lag_seconds NaN"));
    }
}
