use async_trait::async_trait;
use rustok_api::{PortActorKind, PortCallPolicy, PortContext, PortError, PortErrorKind};
pub use rustok_core::events::TransactionalEventWriter;
use serde::{Deserialize, Serialize};

const PLATFORM_TENANT_ID: &str = "platform";

/// Require platform service authority and shared write semantics for relay control calls.
pub fn require_outbox_relay_policy(context: &PortContext) -> Result<(), PortError> {
    if context.tenant_id != PLATFORM_TENANT_ID
        || context.actor.id.trim().is_empty()
        || !matches!(
            &context.actor.kind,
            &PortActorKind::Service | &PortActorKind::System
        )
    {
        return Err(PortError::forbidden(
            "outbox.relay_platform_actor_required",
            "outbox relay control is restricted to platform service actors",
        ));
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
    fn validate(&self) -> Result<(), PortError> {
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

#[async_trait]
impl OutboxRelayPort for crate::OutboxRelay {
    async fn process_pending_once(
        &self,
        context: PortContext,
        request: OutboxRelayRunOnceRequest,
    ) -> Result<OutboxRelayRunOnceProjection, PortError> {
        require_outbox_relay_policy(&context)?;
        request.validate()?;
        // The deadline is enforced, not merely required to be present: a
        // pass that overruns it is aborted and its claimed rows become
        // eligible again when their claim leases expire.
        let run = self.process_pending_once_report(request.max_batch_hint);
        match context.deadline_ms {
            Some(deadline_ms) if deadline_ms > 0 => {
                let deadline = relay_deadline(
                    tokio::time::Instant::now(),
                    std::time::Duration::from_millis(deadline_ms),
                )?;
                match tokio::time::timeout_at(deadline, run).await {
                    Ok(result) => result.map_err(map_outbox_error),
                    Err(_elapsed) => {
                        return Err(PortError::timeout(
                            "outbox.deadline_exceeded",
                            "outbox relay pass exceeded its deadline",
                        ));
                    }
                }
            }
            _ => run.await.map_err(map_outbox_error),
        }
    }
}

fn relay_deadline(
    start: tokio::time::Instant,
    budget: std::time::Duration,
) -> Result<tokio::time::Instant, PortError> {
    start.checked_add(budget).ok_or_else(|| {
        PortError::validation(
            "outbox.deadline_out_of_range",
            "outbox relay deadline is outside the supported clock range",
        )
    })
}

fn map_outbox_error(error: rustok_core::Error) -> PortError {
    match error {
        rustok_core::Error::Validation(message) => {
            PortError::validation("outbox.relay_validation_failed", message)
        }
        rustok_core::Error::NotFound(message) => {
            PortError::not_found("outbox.relay_resource_not_found", message)
        }
        rustok_core::Error::Forbidden(message) => {
            PortError::forbidden("outbox.relay_forbidden", message)
        }
        other => PortError::unavailable("outbox.relay_failed", other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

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
    fn map_outbox_error_validation_and_internal() {
        let err_val = rustok_core::Error::Validation("invalid claim_ttl".to_string());
        let mapped_val = map_outbox_error(err_val);
        assert_eq!(mapped_val.kind, PortErrorKind::Validation);
        assert_eq!(mapped_val.code, "outbox.relay_validation_failed");

        let err_internal = rustok_core::Error::Internal("db unreachable".to_string());
        let mapped_internal = map_outbox_error(err_internal);
        assert_eq!(mapped_internal.kind, PortErrorKind::Unavailable);
        assert_eq!(mapped_internal.code, "outbox.relay_failed");
    }

    #[test]
    fn relay_deadline_rejects_unrepresentable_clock_range() {
        let error = relay_deadline(tokio::time::Instant::now(), Duration::MAX).unwrap_err();
        assert_eq!(error.code, "outbox.deadline_out_of_range");
    }

    #[test]
    fn map_outbox_error_preserves_not_found_and_forbidden_semantics() {
        let not_found = map_outbox_error(rustok_core::Error::NotFound("event missing".into()));
        assert_eq!(not_found.kind, PortErrorKind::NotFound);
        assert_eq!(not_found.code, "outbox.relay_resource_not_found");
        assert!(!not_found.retryable);

        let forbidden = map_outbox_error(rustok_core::Error::Forbidden("access denied".into()));
        assert_eq!(forbidden.kind, PortErrorKind::Forbidden);
        assert_eq!(forbidden.code, "outbox.relay_forbidden");
        assert!(!forbidden.retryable);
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
            retry_total: 2,
            dlq_total: 0,
            processed_total: 5,
        };
        let proj_json = serde_json::to_string(&proj).expect("serialize projection");
        let proj_de: OutboxRelayRunOnceProjection =
            serde_json::from_str(&proj_json).expect("deserialize projection");
        assert_eq!(proj, proj_de);
    }
}
