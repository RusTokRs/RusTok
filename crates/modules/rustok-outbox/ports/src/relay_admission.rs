use crate::{MAX_RELAY_BATCH_SIZE, require_outbox_relay_policy};
use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use serde::{Deserialize, Serialize};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

/// Upper bound on local and cluster-policy simultaneous dispatches.
pub const MAX_RELAY_CONCURRENCY: usize = 1_024;
const MAX_RELAY_INTERVAL: Duration = Duration::from_secs(3650 * 86_400);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayConfig {
    pub batch_size: u64,
    pub max_attempts: i32,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    pub max_concurrency: usize,
    pub claim_ttl: Duration,
    /// Hard bound on one transport dispatch. Must stay strictly below
    /// `claim_ttl`: a dispatch that outlives its claim lease can be
    /// reclaimed and delivered a second time while the first attempt is
    /// still running, and its completion update is then rejected.
    pub publish_timeout: Duration,
    pub worker_id: String,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            batch_size: 100,
            max_attempts: 5,
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            max_concurrency: 8,
            claim_ttl: Duration::from_secs(60),
            publish_timeout: Duration::from_secs(30),
            worker_id: format!("relay-{}", Uuid::new_v4()),
        }
    }
}

impl RelayConfig {
    pub fn validate(&self) -> Result<(), PortError> {
        if self.batch_size == 0 || self.batch_size > MAX_RELAY_BATCH_SIZE {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                format!("outbox relay batch_size must be between 1 and {MAX_RELAY_BATCH_SIZE}"),
            ));
        }
        if self.max_concurrency > MAX_RELAY_CONCURRENCY {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                format!("outbox relay max_concurrency must not exceed {MAX_RELAY_CONCURRENCY}"),
            ));
        }
        if self.publish_timeout.is_zero() {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox relay publish_timeout must be greater than zero".to_string(),
            ));
        }
        if self.claim_ttl.saturating_sub(self.publish_timeout) <= Duration::from_millis(1) {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox relay claim_ttl must exceed publish_timeout by more than one millisecond"
                    .to_string(),
            ));
        }
        if self.max_attempts <= 0 {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox relay max_attempts must be greater than zero".to_string(),
            ));
        }
        if self.max_concurrency == 0 {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox relay max_concurrency must be greater than zero".to_string(),
            ));
        }
        if self.claim_ttl.is_zero() {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox relay claim_ttl must be greater than zero".to_string(),
            ));
        }
        // `claimed_by` is capped at 128 bytes and also carries a per-claim
        // fencing nonce (`{worker_id}:{uuid}`), so the worker id itself must
        // leave room for it.
        if self.worker_id.contains('\0')
            || self.worker_id.trim().is_empty()
            || self.worker_id.len() > 64
        {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox relay worker_id must contain 1 to 64 bytes without NUL".to_string(),
            ));
        }
        if self.backoff_base < Duration::from_millis(1) {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox relay backoff_base must be at least one millisecond".to_string(),
            ));
        }
        if self.backoff_max < self.backoff_base {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox relay backoff_max must be greater than or equal to backoff_base"
                    .to_string(),
            ));
        }
        if !self.backoff_base.subsec_nanos().is_multiple_of(1_000_000)
            || !self.backoff_max.subsec_nanos().is_multiple_of(1_000_000)
        {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox retry backoff must use whole milliseconds",
            ));
        }
        if !self.claim_ttl.subsec_nanos().is_multiple_of(1_000_000) {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox claim_ttl must use whole milliseconds".to_string(),
            ));
        }
        if self.claim_ttl > MAX_RELAY_INTERVAL || self.backoff_max > MAX_RELAY_INTERVAL {
            return Err(PortError::validation(
                "outbox.relay_policy_invalid",
                "outbox relay intervals must not exceed 3650 days".to_string(),
            ));
        }
        Ok(())
    }
}

/// Exact runtime policy admitted by the owner while holding the caller's SQL
/// transaction. This is not a committed receipt or a reservation of capacity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayAdmissionEvidence {
    pub policy: RelayConfig,
    pub cluster_max_in_flight: u64,
}

impl RelayAdmissionEvidence {
    pub fn validate(&self, expected: &RelayConfig) -> Result<(), PortError> {
        expected.validate()?;
        if &self.policy != expected
            || !(1..=MAX_RELAY_CONCURRENCY as u64).contains(&self.cluster_max_in_flight)
        {
            return Err(PortError::conflict(
                "outbox.relay_admission_mismatch",
                "relay admission evidence does not match the requested policy or cluster bound",
            ));
        }
        Ok(())
    }
}

/// Native borrowed-transaction participant. Must run before other SQL in the
/// transaction (READ COMMITTED and owner lock ordering). Never opens or
/// commits a second transaction; a wire implementation cannot claim this proof.
#[async_trait]
pub trait OutboxRelayAdmissionPort: Send + Sync {
    type Transaction: Sync;
    async fn admit_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        policy: &RelayConfig,
    ) -> Result<RelayAdmissionEvidence, PortError>;
}

pub type SharedOutboxRelayAdmissionPort<T> = Arc<dyn OutboxRelayAdmissionPort<Transaction = T>>;

/// Host selection of the policy and its transaction authority. An absent
/// authority fails closed; the consumer never creates a local provider.
pub struct RelayAdmissionBinding<T: Sync> {
    pub policy: RelayConfig,
    provider: Option<SharedOutboxRelayAdmissionPort<T>>,
}

impl<T: Sync> RelayAdmissionBinding<T> {
    pub fn new(policy: RelayConfig, provider: Option<SharedOutboxRelayAdmissionPort<T>>) -> Self {
        Self { policy, provider }
    }
    fn selected(&self) -> Result<&SharedOutboxRelayAdmissionPort<T>, PortError> {
        self.policy.validate()?;
        self.provider.as_ref().ok_or_else(|| {
            PortError::unavailable(
                "outbox.relay_admission_unavailable",
                "selected Outbox relay admission authority is unavailable",
            )
        })
    }
    pub fn require_selected(&self) -> Result<(), PortError> {
        self.selected().map(|_| ())
    }
    pub async fn admit_in_tx(
        &self,
        txn: &T,
        context: &PortContext,
    ) -> Result<RelayAdmissionEvidence, PortError> {
        require_outbox_relay_policy(context)?;
        let provider = self.selected()?;
        let evidence = provider.admit_in_tx(txn, context, &self.policy).await?;
        evidence.validate(&self.policy)?;
        Ok(evidence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evidence_binds_exact_config_and_cluster_cap() {
        let config = RelayConfig::default();
        let mut evidence = RelayAdmissionEvidence {
            policy: config.clone(),
            cluster_max_in_flight: 2,
        };
        assert!(evidence.validate(&config).is_ok());
        evidence.cluster_max_in_flight = 0;
        assert!(evidence.validate(&config).is_err());
        evidence.cluster_max_in_flight = MAX_RELAY_CONCURRENCY as u64 + 1;
        assert!(evidence.validate(&config).is_err());
        evidence.cluster_max_in_flight = 2;
        evidence.policy.worker_id = "substituted".into();
        assert_eq!(
            evidence.validate(&config).unwrap_err().code,
            "outbox.relay_admission_mismatch"
        );
        assert_eq!(
            serde_json::from_str::<RelayConfig>(&serde_json::to_string(&config).unwrap()).unwrap(),
            config
        );
    }
}
