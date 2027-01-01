use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind};
use serde::{Deserialize, Serialize};

use std::{sync::Arc, time::Duration};

/// Maximum rows a relay pass may claim.
pub const MAX_RELAY_BATCH_SIZE: u64 = 10_000;

mod relay_admission;
pub use relay_admission::{
    MAX_RELAY_CONCURRENCY, OutboxRelayAdmissionPort, RelayAdmissionBinding, RelayAdmissionEvidence,
    RelayConfig, SharedOutboxRelayAdmissionPort,
};
mod dlq;
pub use dlq::{
    DlqEvent, DlqFilter, DlqListRequest, DlqPage, DlqReplayAuthority, DlqReplayReceipt,
    DlqReplayRequest, MAX_DLQ_PAGE_SIZE, OutboxDlqPort, SharedOutboxDlqPort,
};
mod historical_route;
pub use historical_route::*;
mod runtime_factory;
pub use runtime_factory::{
    LOCAL_OUTBOX_ROUTE, LocalRelayRuntime, OutboxRuntimeFactory, SharedOutboxRuntimeFactory,
};
mod retention;
pub use retention::{
    DEFAULT_RETENTION_BATCH_SIZE, MAX_RETENTION_BATCH_SIZE, OutboxPruneReport,
    OutboxRetentionConfig, OutboxRetentionPort, OutboxRetentionProjection,
    SharedOutboxRetentionPort,
};

const PLATFORM_TENANT_ID: &str = "platform";

/// Require platform service authority and shared write semantics for relay control calls.
pub fn require_outbox_relay_policy(context: &PortContext) -> Result<(), PortError> {
    require_outbox_worker_policy(
        context,
        "outbox.relay_platform_actor_required",
        "outbox relay control is restricted to platform service actors",
    )
}

pub fn require_outbox_retention_policy(context: &PortContext) -> Result<(), PortError> {
    require_outbox_worker_policy(
        context,
        "outbox.retention_platform_actor_required",
        "outbox retention is restricted to platform service actors",
    )
}

fn require_outbox_worker_policy(
    context: &PortContext,
    actor_code: &str,
    actor_message: &str,
) -> Result<(), PortError> {
    if context.tenant_id != PLATFORM_TENANT_ID
        || context.actor.id.trim().is_empty()
        || !matches!(
            &context.actor.kind,
            &PortActorKind::Service | &PortActorKind::System
        )
    {
        return Err(PortError::forbidden(actor_code, actor_message));
    }
    context
        .require_policy(PortCallPolicy::write())
        .map_err(|error| match error.kind {
            PortErrorKind::Timeout => PortError::timeout(
                "outbox.deadline_required",
                "outbox port calls require deadline semantics",
            ),
            PortErrorKind::Validation => PortError::validation(
                "outbox.idempotency_required",
                "outbox write-like port calls require an idempotency key",
            ),
            _ => error,
        })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxRelayRunOnceRequest {
    pub max_batch_hint: Option<u64>,
}

impl OutboxRelayRunOnceRequest {
    pub fn validate(&self) -> Result<(), PortError> {
        if self.max_batch_hint == Some(0) {
            return Err(PortError::validation(
                "outbox.max_batch_hint_invalid",
                "outbox max_batch_hint must be greater than zero",
            ));
        }
        Ok(())
    }
}

/// Outcome of one relay pass.
///
/// Every counter describes durable outcomes joined by this invocation, not
/// a delta of shared lifetime metrics. Failed or timed-out passes return an
/// error even if earlier waves committed some outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxRelayRunOnceProjection {
    pub claimed_count: usize,
    pub success_total: u64,
    pub failure_total: u64,
    pub retry_total: u64,
    pub dlq_total: u64,
    pub processed_total: u64,
}

/// Transport-neutral owner boundary for operator/worker relay execution.
#[async_trait]
pub trait OutboxRelayPort: Send + Sync {
    async fn process_pending_once(
        &self,
        context: PortContext,
        request: OutboxRelayRunOnceRequest,
    ) -> Result<OutboxRelayRunOnceProjection, PortError>;
}

impl OutboxRelayRunOnceProjection {
    pub fn validate(&self, request: &OutboxRelayRunOnceRequest) -> Result<(), PortError> {
        request.validate()?;
        let bound = request
            .max_batch_hint
            .unwrap_or(MAX_RELAY_BATCH_SIZE)
            .min(MAX_RELAY_BATCH_SIZE);
        if self.claimed_count as u64 > bound
            || self.processed_total != self.claimed_count as u64
            || self.success_total.checked_add(self.failure_total) != Some(self.processed_total)
            || self.retry_total.checked_add(self.dlq_total) != Some(self.failure_total)
        {
            return Err(PortError::unavailable(
                "outbox.relay_projection_invalid",
                "outbox relay returned inconsistent pass counters",
            ));
        }
        Ok(())
    }
}

/// In-process selected worker capability. Startup and lifetime metrics are
/// host lifecycle operations, not additional remotely exposed relay commands.
/// The selected instance must own the same route for all three operations.
#[async_trait]
pub trait OutboxRelayRuntimePort: OutboxRelayPort {
    async fn verify_startup_route(&self) -> Result<(), PortError>;
    fn metrics(&self) -> RelayMetricsSnapshot;
}

pub type SharedOutboxRelayRuntimePort = Arc<dyn OutboxRelayRuntimePort>;

#[derive(Clone, Copy, Debug, Default)]
pub struct RelayMetricsSnapshot {
    pub success_total: u64,
    pub failure_total: u64,
    pub retry_total: u64,
    pub dlq_total: u64,
    pub latency_ms_total: u64,
    pub processed_total: u64,
}

// A positive bounded pause gives competing processes a chance to
// reserve released capacity and avoids synchronized polling. This is
// deliberately not a distributed fairness guarantee.
fn admission_delay(minimum: Duration, sample: u128) -> Duration {
    let span_ms = (minimum.as_millis() / 10).clamp(8, 100);
    minimum.saturating_add(Duration::from_millis(1 + (sample % span_ms) as u64))
}

/// Delay between background passes. Preserve the caller's minimum
/// polling interval and apply bounded independent jitter even on success.
/// Call outside any transaction; one-shot operator calls need no delay.
pub fn relay_poll_delay(minimum: Duration) -> Duration {
    admission_delay(minimum, uuid::Uuid::new_v4().as_u128())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_jitter_is_positive_bounded_and_preserves_poll_minimum() {
        for (minimum, span) in [(0, 8), (5, 8), (100, 10), (1000, 100), (60000, 100)] {
            let minimum = Duration::from_millis(minimum);
            assert_eq!(
                admission_delay(minimum, 0),
                minimum + Duration::from_millis(1)
            );
            assert_eq!(
                admission_delay(minimum, span - 1),
                minimum + Duration::from_millis(span as u64)
            );
            assert_eq!(
                admission_delay(minimum, span),
                minimum + Duration::from_millis(1)
            );
            let sampled = relay_poll_delay(minimum);
            assert!(sampled > minimum && sampled <= minimum + Duration::from_millis(span as u64));
        }
        assert_eq!(admission_delay(Duration::MAX, 0), Duration::MAX);
    }

    fn test_context() -> PortContext {
        PortContext::new(
            "platform",
            rustok_api::PortActor::service("outbox-test"),
            "en",
            "outbox-test",
        )
    }

    #[test]
    fn require_outbox_relay_policy_valid() {
        let ctx = test_context()
            .with_idempotency_key("idem-123")
            .with_deadline(Duration::from_secs(5));
        assert!(require_outbox_relay_policy(&ctx).is_ok());
    }

    #[test]
    fn require_outbox_relay_policy_rejects_non_platform_actors() {
        let user = PortContext::new(
            "platform",
            rustok_api::PortActor::user("user-1"),
            "en",
            "correlation",
        )
        .with_idempotency_key("relay-pass-1")
        .with_deadline(Duration::from_secs(5));
        assert_eq!(
            require_outbox_relay_policy(&user).unwrap_err().kind,
            PortErrorKind::Forbidden
        );

        let tenant_service = PortContext::new(
            "tenant-1",
            rustok_api::PortActor::service("tenant-worker"),
            "en",
            "correlation",
        )
        .with_idempotency_key("relay-pass-1")
        .with_deadline(Duration::from_secs(5));
        assert_eq!(
            require_outbox_relay_policy(&tenant_service)
                .unwrap_err()
                .kind,
            PortErrorKind::Forbidden
        );

        let platform_system = PortContext::new(
            "platform",
            rustok_api::PortActor::system(),
            "en",
            "correlation",
        )
        .with_idempotency_key("relay-pass-1")
        .with_deadline(Duration::from_secs(5));
        assert!(require_outbox_relay_policy(&platform_system).is_ok());
    }

    #[test]
    fn require_outbox_relay_policy_missing_idempotency() {
        let ctx = test_context().with_deadline(Duration::from_secs(5));
        let err = require_outbox_relay_policy(&ctx).unwrap_err();
        assert_eq!(err.kind, PortErrorKind::Validation);
        assert_eq!(err.code, "outbox.idempotency_required");
    }

    #[test]
    fn require_outbox_relay_policy_missing_deadline() {
        let ctx = test_context().with_idempotency_key("idem-123");
        let err = require_outbox_relay_policy(&ctx).unwrap_err();
        assert_eq!(err.kind, PortErrorKind::Timeout);
        assert_eq!(err.code, "outbox.deadline_required");
    }

    #[test]
    fn only_zero_batch_hint_is_rejected_at_request_boundary() {
        let invalid = OutboxRelayRunOnceRequest {
            max_batch_hint: Some(0),
        };
        let error = invalid.validate().unwrap_err();
        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, "outbox.max_batch_hint_invalid");
        for max_batch_hint in [None, Some(1), Some(u64::MAX)] {
            assert!(
                OutboxRelayRunOnceRequest { max_batch_hint }
                    .validate()
                    .is_ok()
            );
        }
    }

    #[test]
    fn outbox_relay_request_and_projection_serde() {
        let req = OutboxRelayRunOnceRequest {
            max_batch_hint: Some(42),
        };
        let req_json = serde_json::to_string(&req).expect("serialize request");
        let req_de: OutboxRelayRunOnceRequest =
            serde_json::from_str(&req_json).expect("deserialize request");
        assert_eq!(req, req_de);

        let proj = OutboxRelayRunOnceProjection {
            claimed_count: 5,
            success_total: 4,
            failure_total: 1,
            retry_total: 1,
            dlq_total: 0,
            processed_total: 5,
        };
        let proj_json = serde_json::to_string(&proj).expect("serialize projection");
        let proj_de: OutboxRelayRunOnceProjection =
            serde_json::from_str(&proj_json).expect("deserialize projection");
        assert_eq!(proj, proj_de);
        assert!(proj.validate(&req).is_ok());
        assert!(
            proj.validate(&OutboxRelayRunOnceRequest {
                max_batch_hint: Some(4)
            })
            .is_err()
        );
        let mut bad = proj;
        bad.failure_total = u64::MAX;
        assert!(bad.validate(&req).is_err());
    }
}
