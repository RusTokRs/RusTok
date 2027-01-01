//! Portable count-only consumer poison observation.
use crate::{ConsumerPoisonReceiptError, validate_identity_part};

/// Bounded aggregate view of neutral poison-result progress for one consumer group.
///
/// The snapshot intentionally excludes delivery identifiers, source coordinates, exact
/// payloads, error classifications, publisher identities, and timestamps. Expired
/// publication claims are a subset of `publishing` and are reported only as a count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerPoisonReceiptSummary {
    consumer_group: String,
    total: u64,
    reserved: u64,
    publishing: u64,
    expired_publishing: u64,
    published: u64,
    acknowledged: u64,
}

impl ConsumerPoisonReceiptSummary {
    /// Construct the bounded aggregate from the selected owner's observed counts.
    pub fn new(
        consumer_group: impl Into<String>,
        total: u64,
        reserved: u64,
        publishing: u64,
        expired_publishing: u64,
        published: u64,
        acknowledged: u64,
    ) -> Result<Self, ConsumerPoisonReceiptError> {
        let summary = Self {
            consumer_group: consumer_group.into(),
            total,
            reserved,
            publishing,
            expired_publishing,
            published,
            acknowledged,
        };
        summary.validate_for(&summary.consumer_group)?;
        Ok(summary)
    }

    /// Bind even an empty aggregate to the exact requested consumer group.
    pub fn validate_for(&self, consumer_group: &str) -> Result<(), ConsumerPoisonReceiptError> {
        validate_identity_part("consumer_group", consumer_group)?;
        if self.consumer_group != consumer_group {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        let recognized = self
            .reserved
            .checked_add(self.publishing)
            .and_then(|value| value.checked_add(self.published))
            .and_then(|value| value.checked_add(self.acknowledged))
            .ok_or_else(|| invalid_summary("aggregate state count overflow"))?;
        if recognized != self.total {
            return Err(ConsumerPoisonReceiptError::InvalidStoredState(
                "aggregate state counts do not match the total receipt count".into(),
            ));
        }
        if self.expired_publishing > self.publishing {
            return Err(invalid_summary(
                "expired publishing receipts exceed total publishing count",
            ));
        }
        Ok(())
    }

    pub const fn total(&self) -> u64 {
        self.total
    }

    pub const fn reserved(&self) -> u64 {
        self.reserved
    }

    pub const fn publishing(&self) -> u64 {
        self.publishing
    }

    pub const fn expired_publishing(&self) -> u64 {
        self.expired_publishing
    }

    pub const fn published(&self) -> u64 {
        self.published
    }

    pub const fn acknowledged(&self) -> u64 {
        self.acknowledged
    }

    pub const fn has_recovery_work(&self) -> bool {
        self.reserved > 0 || self.publishing > 0
    }

    pub const fn has_expired_claims(&self) -> bool {
        self.expired_publishing > 0
    }
}

fn invalid_summary(reason: &'static str) -> ConsumerPoisonReceiptError {
    ConsumerPoisonReceiptError::Storage(format!(
        "invalid consumer poison receipt summary: {reason}"
    ))
}

/// Selected count-only observation authority. No row identities, payloads,
/// diagnostics or mutations are exposed.
#[async_trait::async_trait]
pub trait ConsumerPoisonInspectionPort: Send + Sync {
    async fn summarize(
        &self,
        consumer_group: &str,
    ) -> Result<ConsumerPoisonReceiptSummary, ConsumerPoisonReceiptError>;
}

pub type SharedConsumerPoisonInspectionPort = std::sync::Arc<dyn ConsumerPoisonInspectionPort>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_checks_exact_group_even_if_empty() {
        let empty = ConsumerPoisonReceiptSummary::new("group-a", 0, 0, 0, 0, 0, 0).unwrap();
        empty.validate_for("group-a").unwrap();
        assert!(matches!(
            empty.validate_for("group-b"),
            Err(ConsumerPoisonReceiptError::IdentityConflict)
        ));
        assert!(ConsumerPoisonReceiptSummary::new(" group-a", 0, 0, 0, 0, 0, 0).is_err());
    }

    #[test]
    fn summary_rejects_inconsistent_overflow_and_expiry_counts() {
        assert!(ConsumerPoisonReceiptSummary::new("group", 2, 1, 0, 0, 0, 0).is_err());
        assert!(
            ConsumerPoisonReceiptSummary::new("group", u64::MAX, u64::MAX, 1, 0, 0, 0).is_err()
        );
        assert!(ConsumerPoisonReceiptSummary::new("group", 1, 0, 1, 2, 0, 0).is_err());
        let valid = ConsumerPoisonReceiptSummary::new("group", 5, 1, 2, 1, 1, 1).unwrap();
        assert!(valid.has_recovery_work() && valid.has_expired_claims());
    }
}
