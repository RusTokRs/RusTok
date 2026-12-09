//! SQL delivery settings and bounded retention policy owned by Events.

use std::time::Duration;

use rustok_core::{Error, Result};
#[cfg(feature = "outbox-worker")]
use rustok_outbox::RelayConfig;
use rustok_outbox_storage::MAX_RETENTION_BATCH_SIZE as MAX_OUTBOX_RETENTION_BATCH_SIZE;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};

#[cfg(feature = "outbox-worker")]
use crate::outbox_retention_worker::OutboxRetentionRuntimeConfig;
use crate::outbox_retention_worker::OwnerReceiptRetentionRuntimeConfig;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RelayRetryPolicy {
    #[serde(default = "default_relay_max_attempts")]
    pub max_attempts: i32,
    #[serde(default = "default_relay_backoff_base_ms")]
    pub base_backoff_ms: u64,
    #[serde(default = "default_relay_backoff_max_ms")]
    pub max_backoff_ms: u64,
}

impl Default for RelayRetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: default_relay_max_attempts(),
            base_backoff_ms: default_relay_backoff_base_ms(),
            max_backoff_ms: default_relay_backoff_max_ms(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DlqSettings {
    #[serde(default = "default_dlq_enabled")]
    pub enabled: bool,
    #[serde(default = "default_dlq_max_attempts")]
    pub max_attempts: i32,
}

impl Default for DlqSettings {
    fn default() -> Self {
        Self {
            enabled: default_dlq_enabled(),
            max_attempts: default_dlq_max_attempts(),
        }
    }
}

/// Bounded retention for delivered outbox rows.
///
/// The outbox is both the delivery queue and the durable record of what was
/// delivered, so retention only ever removes rows that reached the transport
/// (`status = 'dispatched'` with a `dispatched_at` older than the window).
/// Undelivered rows still owe a delivery and are never pruned. Failed rows
/// have a separate, explicitly configured retention window.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OutboxRetentionSettings {
    #[serde(default = "default_outbox_retention_enabled")]
    pub enabled: bool,
    #[serde(default = "default_outbox_retention_days")]
    pub retention_days: u64,
    #[serde(default = "default_outbox_retention_batch_size")]
    pub batch_size: u64,
    #[serde(default = "default_outbox_retention_interval_seconds")]
    pub interval_seconds: u64,
    /// Days a dead-lettered event is kept; 0 keeps the DLQ forever.
    #[serde(default = "default_outbox_failed_retention_days")]
    pub failed_retention_days: u64,
    /// Days a terminal owner-operation receipt is kept in either Events
    /// profile. Zero keeps receipts forever. A retry after pruning can run
    /// the operation again.
    #[serde(default = "default_outbox_receipt_retention_days")]
    pub receipt_retention_days: u64,
}

impl Default for OutboxRetentionSettings {
    fn default() -> Self {
        Self {
            enabled: default_outbox_retention_enabled(),
            retention_days: default_outbox_retention_days(),
            batch_size: default_outbox_retention_batch_size(),
            interval_seconds: default_outbox_retention_interval_seconds(),
            failed_retention_days: default_outbox_failed_retention_days(),
            receipt_retention_days: default_outbox_receipt_retention_days(),
        }
    }
}

fn default_relay_max_attempts() -> i32 {
    5
}

fn default_relay_backoff_base_ms() -> u64 {
    1_000
}

fn default_relay_backoff_max_ms() -> u64 {
    60_000
}

fn default_dlq_enabled() -> bool {
    true
}

fn default_dlq_max_attempts() -> i32 {
    10
}

fn default_outbox_retention_enabled() -> bool {
    true
}

fn default_outbox_retention_days() -> u64 {
    30
}

fn default_outbox_retention_batch_size() -> u64 {
    rustok_outbox_storage::DEFAULT_RETENTION_BATCH_SIZE
}

fn default_outbox_retention_interval_seconds() -> u64 {
    3_600
}

fn default_outbox_failed_retention_days() -> u64 {
    0
}

fn default_outbox_receipt_retention_days() -> u64 {
    90
}

/// Upper bound of the configurable retention window.
///
/// A delivered-event window longer than ten years is not a retention policy but
/// unbounded table growth, so the bound is rejected at boot instead of silently
/// keeping every delivered row forever.
const MAX_OUTBOX_RETENTION_DAYS: u64 = 3_650;
const MAX_OUTBOX_RETENTION_INTERVAL_SECONDS: u64 = 86_400;
/// Convert the selected Events retry/DLQ policy into an admitted relay configuration.
#[cfg(feature = "outbox-worker")]
pub fn resolve_outbox_relay_config(
    batch_size: u64,
    max_concurrency: usize,
    claim_ttl_ms: u64,
    retry: &RelayRetryPolicy,
    dlq: &DlqSettings,
) -> RelayConfig {
    RelayConfig {
        batch_size,
        max_attempts: if dlq.enabled {
            dlq.max_attempts
        } else {
            retry.max_attempts
        },
        backoff_base: Duration::from_millis(retry.base_backoff_ms),
        backoff_max: Duration::from_millis(retry.max_backoff_ms),
        max_concurrency,
        claim_ttl: Duration::from_millis(claim_ttl_ms),
        // Leave settlement time inside the lease and cap publication at 30s.
        publish_timeout: Duration::from_millis((claim_ttl_ms / 2).clamp(1, 30_000)),
        ..RelayConfig::default()
    }
}

/// Turns the configured retention policy into the worker's runtime shape.
///
/// Returns `None` when retention is disabled: the outbox then keeps every
/// delivered row and readiness does not report a missing retention worker.
#[cfg(feature = "outbox-worker")]
pub fn resolve_outbox_retention(
    db: &DatabaseConnection,
    settings: &OutboxRetentionSettings,
) -> Result<Option<OutboxRetentionRuntimeConfig>> {
    let Some(receipts) = resolve_owner_receipt_retention(db, settings)? else {
        return Ok(None);
    };

    if settings.retention_days == 0 || settings.retention_days > MAX_OUTBOX_RETENTION_DAYS {
        return Err(Error::Validation(format!(
            "events.outbox_retention.retention_days must be between 1 and {MAX_OUTBOX_RETENTION_DAYS}"
        )));
    }
    if settings.failed_retention_days > MAX_OUTBOX_RETENTION_DAYS {
        return Err(Error::Validation(format!(
            "events.outbox_retention.failed_retention_days must be between 0 (keep forever) and {MAX_OUTBOX_RETENTION_DAYS}"
        )));
    }
    let retention = rustok_outbox::OutboxRetentionConfig {
        retention: chrono::Duration::days(i64::try_from(settings.retention_days).map_err(
            |_| Error::Validation("outbox retention window is out of range".to_string()),
        )?),
        batch_size: receipts.batch_size,
        failed_retention: (settings.failed_retention_days > 0)
            .then(|| chrono::Duration::days(settings.failed_retention_days as i64)),
        receipt_retention: receipts.window,
    };
    retention.validate().map_err(|error| {
        Error::Validation(format!(
            "outbox retention configuration is invalid: {error}"
        ))
    })?;

    Ok(Some(OutboxRetentionRuntimeConfig {
        interval: receipts.interval,
        retention: rustok_outbox::OutboxRetention::new(receipts.db).with_config(retention),
    }))
}

pub fn resolve_owner_receipt_retention(
    db: &DatabaseConnection,
    settings: &OutboxRetentionSettings,
) -> Result<Option<OwnerReceiptRetentionRuntimeConfig>> {
    if !settings.enabled {
        return Ok(None);
    }
    if settings.batch_size == 0 || settings.batch_size > MAX_OUTBOX_RETENTION_BATCH_SIZE {
        return Err(Error::Validation(format!(
            "events.outbox_retention.batch_size must be between 1 and {MAX_OUTBOX_RETENTION_BATCH_SIZE}"
        )));
    }
    if !(1..=MAX_OUTBOX_RETENTION_INTERVAL_SECONDS).contains(&settings.interval_seconds) {
        return Err(Error::Validation(format!(
            "events.outbox_retention.interval_seconds must be between 1 and {MAX_OUTBOX_RETENTION_INTERVAL_SECONDS}"
        )));
    }
    if settings.receipt_retention_days > MAX_OUTBOX_RETENTION_DAYS {
        return Err(Error::Validation(format!(
            "events.outbox_retention.receipt_retention_days must be between 0 (keep forever) and {MAX_OUTBOX_RETENTION_DAYS}"
        )));
    }
    Ok(Some(OwnerReceiptRetentionRuntimeConfig {
        db: db.clone(),
        interval: Duration::from_secs(settings.interval_seconds),
        window: (settings.receipt_retention_days > 0)
            .then(|| chrono::Duration::days(settings.receipt_retention_days as i64)),
        batch_size: settings.batch_size,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "outbox-worker")]
    #[test]
    fn outbox_retention_batch_limit_matches_storage_contract() {
        let db = DatabaseConnection::default();
        let settings = OutboxRetentionSettings {
            enabled: true,
            retention_days: 30,
            batch_size: MAX_OUTBOX_RETENTION_BATCH_SIZE + 1,
            interval_seconds: 60,
            ..Default::default()
        };
        let error = match resolve_outbox_retention(&db, &settings) {
            Err(error) => error,
            Ok(_) => panic!("retention batch size must respect the storage bound"),
        };
        assert!(error.to_string().contains(&format!(
            "batch_size must be between 1 and {MAX_OUTBOX_RETENTION_BATCH_SIZE}"
        )));
    }

    #[cfg(feature = "outbox-worker")]
    #[test]
    fn outbox_retention_rejects_intervals_that_can_disable_pruning() {
        let db = DatabaseConnection::default();
        let settings = OutboxRetentionSettings {
            enabled: true,
            retention_days: 30,
            batch_size: 100,
            interval_seconds: MAX_OUTBOX_RETENTION_INTERVAL_SECONDS + 1,
            ..Default::default()
        };
        let error = match resolve_outbox_retention(&db, &settings) {
            Err(error) => error,
            Ok(_) => panic!("retention polling must remain bounded"),
        };
        assert!(
            error
                .to_string()
                .contains("interval_seconds must be between")
        );
    }

    #[cfg(feature = "outbox-worker")]
    #[test]
    fn relay_policy_keeps_settlement_time_and_respects_dlq_selection() {
        let retry = RelayRetryPolicy::default();
        let mut dlq = DlqSettings::default();
        let config = resolve_outbox_relay_config(100, 8, 60_000, &retry, &dlq);
        assert_eq!(config.max_attempts, dlq.max_attempts);
        assert_eq!(config.publish_timeout, Duration::from_secs(30));
        dlq.enabled = false;
        let config = resolve_outbox_relay_config(100, 8, 2_000, &retry, &dlq);
        assert_eq!(config.max_attempts, retry.max_attempts);
        assert_eq!(config.publish_timeout, Duration::from_secs(1));
    }

    #[test]
    fn standalone_receipts_do_not_require_valid_event_row_retention() {
        let db = DatabaseConnection::default();
        let settings = OutboxRetentionSettings {
            retention_days: 0,
            failed_retention_days: u64::MAX,
            receipt_retention_days: 0,
            ..Default::default()
        };
        let receipts = resolve_owner_receipt_retention(&db, &settings)
            .expect("valid receipt policy")
            .expect("enabled");
        assert!(receipts.window.is_none());
        #[cfg(feature = "outbox-worker")]
        assert!(resolve_outbox_retention(&db, &settings).is_err());
    }
}
