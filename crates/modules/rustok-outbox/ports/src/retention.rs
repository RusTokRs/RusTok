use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Maximum candidate IDs per bounded event or receipt retention delete.
pub const MAX_RETENTION_BATCH_SIZE: u64 = 10_000;
/// Default bounded batch for event and owner-operation receipt retention.
pub const DEFAULT_RETENTION_BATCH_SIZE: u64 = 500;

/// Retention window and batch size of the delivered-event pruner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxRetentionConfig {
    /// How long a delivered event is kept before it may be pruned.
    pub retention: chrono::Duration,
    pub batch_size: u64,
    /// How long a dead-lettered (`failed`) event is kept before it may be
    /// pruned, measured from `created_at`. `None` (the default) keeps the
    /// DLQ forever: pruning it is an explicit operator decision, because a
    /// failed row is the only record that the event never landed. Required
    /// consumer acknowledgements remain mandatory even with this window.
    pub failed_retention: Option<chrono::Duration>,
    /// How long a terminal (`completed`/`failed`) owner-operation receipt
    /// is kept before it may be pruned, measured from `completed_at`.
    /// `None` (the default) keeps receipts forever; once a receipt is
    /// pruned, a late retry with the same idempotency key runs again.
    pub receipt_retention: Option<chrono::Duration>,
}

impl Default for OutboxRetentionConfig {
    fn default() -> Self {
        Self {
            retention: chrono::Duration::days(30),
            batch_size: DEFAULT_RETENTION_BATCH_SIZE,
            failed_retention: None,
            receipt_retention: None,
        }
    }
}

impl OutboxRetentionConfig {
    /// Rejects a configuration that would either delete too eagerly or never
    /// finish trimming the table.
    pub fn validate(&self) -> Result<(), PortError> {
        if self.retention <= chrono::Duration::zero() {
            return Err(PortError::validation(
                "outbox.retention_policy_invalid",
                "outbox retention window must be positive".to_string(),
            ));
        }
        if let Some(failed_retention) = self.failed_retention
            && failed_retention <= chrono::Duration::zero()
        {
            return Err(PortError::validation(
                "outbox.retention_policy_invalid",
                "outbox failed-event retention window must be positive".to_string(),
            ));
        }
        if let Some(receipt_retention) = self.receipt_retention
            && receipt_retention <= chrono::Duration::zero()
        {
            return Err(PortError::validation(
                "outbox.retention_policy_invalid",
                "outbox operation-receipt retention window must be positive".to_string(),
            ));
        }
        for window in [
            Some(self.retention),
            self.failed_retention,
            self.receipt_retention,
        ]
        .into_iter()
        .flatten()
        {
            if window != chrono::Duration::milliseconds(window.num_milliseconds()) {
                return Err(PortError::validation(
                    "outbox.retention_policy_invalid",
                    "outbox event retention windows must use whole milliseconds",
                ));
            }
        }
        let maximum = chrono::Duration::days(3650);
        if self.retention > maximum
            || self.failed_retention.is_some_and(|window| window > maximum)
            || self
                .receipt_retention
                .is_some_and(|window| window > maximum)
        {
            return Err(PortError::validation(
                "outbox.retention_policy_invalid",
                "outbox retention windows must not exceed 3650 days".to_string(),
            ));
        }
        if !(1..=MAX_RETENTION_BATCH_SIZE).contains(&self.batch_size) {
            return Err(PortError::validation(
                "outbox.retention_policy_invalid",
                format!(
                    "outbox retention batch size must be between 1 and {}",
                    MAX_RETENTION_BATCH_SIZE
                ),
            ));
        }
        Ok(())
    }
}

/// Result of one bounded prune run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxPruneReport {
    /// Delivered rows deleted by this run.
    pub pruned: u64,
    /// Dead-lettered rows deleted by this run (only when a failed-event
    /// retention window is configured).
    pub pruned_failed: u64,
    /// Terminal owner-operation receipts deleted by this run (only when a
    /// receipt retention window is configured).
    pub pruned_receipts: u64,
    /// Whether a candidate batch filled its limit. Busy skipped rows may
    /// still remain even when this is false.
    pub batch_exhausted: bool,
}

/// One selected, configured platform retention capability. The policy in the
/// request must exactly match the owner's bound policy before any deletion.
/// A call key identifies an invocation, not a durable same-key replay receipt.
#[async_trait]
pub trait OutboxRetentionPort: Send + Sync {
    async fn prune_once(
        &self,
        context: PortContext,
        policy: OutboxRetentionConfig,
    ) -> Result<OutboxRetentionProjection, PortError>;
}

pub type SharedOutboxRetentionPort = Arc<dyn OutboxRetentionPort>;

/// A successful sweep reports committed results under the exact policy.
/// Failure or timeout may follow earlier committed batches; do not infer
/// that no rows were removed or replay an old aggregate count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxRetentionProjection {
    pub policy: OutboxRetentionConfig,
    pub report: OutboxPruneReport,
}

impl OutboxRetentionProjection {
    pub fn validate(&self, expected: &OutboxRetentionConfig) -> Result<(), PortError> {
        expected.validate()?;
        if &self.policy != expected {
            return Err(PortError::conflict(
                "outbox.retention_policy_mismatch",
                "retention response does not match the selected policy",
            ));
        }
        let counts = [
            self.report.pruned,
            self.report.pruned_failed,
            self.report.pruned_receipts,
        ];
        if counts.iter().any(|&count| count > expected.batch_size)
            || (expected.failed_retention.is_none() && self.report.pruned_failed != 0)
            || (expected.receipt_retention.is_none() && self.report.pruned_receipts != 0)
            || (!self.report.batch_exhausted && counts.contains(&expected.batch_size))
        {
            return Err(PortError::invariant_violation(
                "outbox.retention_projection_invalid",
                "retention sweep returned inconsistent policy or batch evidence",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_policy_and_independent_batch_bounds() {
        let policy = OutboxRetentionConfig {
            batch_size: 2,
            failed_retention: Some(chrono::Duration::days(30)),
            receipt_retention: Some(chrono::Duration::days(90)),
            ..Default::default()
        };
        let valid = OutboxRetentionProjection {
            policy,
            report: OutboxPruneReport {
                pruned: 2,
                pruned_failed: 2,
                pruned_receipts: 2,
                batch_exhausted: true,
            },
        };
        assert!(valid.validate(&policy).is_ok());
        let mut bad = valid;
        bad.report.pruned = 3;
        assert!(bad.validate(&policy).is_err());
        let mut bad = valid;
        bad.report.batch_exhausted = false;
        assert!(bad.validate(&policy).is_err());
        let mut foreign = policy;
        foreign.retention = chrono::Duration::days(31);
        assert_eq!(
            valid.validate(&foreign).unwrap_err().code,
            "outbox.retention_policy_mismatch"
        );
        let disabled = OutboxRetentionConfig {
            failed_retention: None,
            receipt_retention: None,
            ..policy
        };
        assert!(
            OutboxRetentionProjection {
                policy: disabled,
                report: valid.report
            }
            .validate(&disabled)
            .is_err()
        );
        // A filled candidate batch need not delete a full batch.
        assert!(
            OutboxRetentionProjection {
                policy,
                report: OutboxPruneReport {
                    batch_exhausted: true,
                    ..Default::default()
                }
            }
            .validate(&policy)
            .is_ok()
        );
    }
    #[test]
    fn policy_rejects_invalid_bounds_and_round_trips() {
        let mut policy = OutboxRetentionConfig::default();
        assert_eq!(
            serde_json::from_str::<OutboxRetentionConfig>(&serde_json::to_string(&policy).unwrap())
                .unwrap(),
            policy
        );
        policy.batch_size = MAX_RETENTION_BATCH_SIZE + 1;
        assert!(policy.validate().is_err());
        policy.batch_size = 1;
        policy.retention = chrono::Duration::microseconds(1);
        assert!(policy.validate().is_err());
        policy.retention = chrono::Duration::days(3651);
        assert!(policy.validate().is_err());
    }
}
