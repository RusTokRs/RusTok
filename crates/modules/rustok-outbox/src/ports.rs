use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
pub use rustok_core::events::TransactionalEventWriter;
pub use rustok_outbox_ports::{
    OutboxRelayPort, OutboxRelayRunOnceProjection, OutboxRelayRunOnceRequest,
    OutboxRelayRuntimePort, RelayMetricsSnapshot, SharedOutboxRelayRuntimePort,
    require_outbox_relay_policy,
};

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
        let deadline_ms = context.deadline_ms.filter(|ms| *ms > 0).ok_or_else(|| {
            PortError::timeout(
                "outbox.deadline_required",
                "outbox port calls require deadline semantics",
            )
        })?;
        let deadline = relay_deadline(
            tokio::time::Instant::now(),
            std::time::Duration::from_millis(deadline_ms),
        )?;
        let run = self.process_pending_once_report(request.max_batch_hint);
        let report = match tokio::time::timeout_at(deadline, run).await {
            Ok(result) => result.map_err(map_outbox_error),
            Err(_elapsed) => Err(PortError::timeout(
                "outbox.deadline_exceeded",
                "outbox relay pass exceeded its deadline",
            )),
        }?;
        report.validate(&request)?;
        Ok(report)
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

#[async_trait]
impl OutboxRelayRuntimePort for crate::OutboxRelay {
    async fn verify_startup_route(&self) -> Result<(), PortError> {
        crate::OutboxRelay::verify_startup_route(self)
            .await
            .map_err(map_outbox_error)
    }
    fn metrics(&self) -> RelayMetricsSnapshot {
        crate::OutboxRelay::metrics(self)
    }
}

#[async_trait]
impl rustok_outbox_ports::OutboxRetentionPort for crate::OutboxRetention {
    async fn prune_once(
        &self,
        context: PortContext,
        policy: rustok_outbox_ports::OutboxRetentionConfig,
    ) -> Result<rustok_outbox_ports::OutboxRetentionProjection, PortError> {
        rustok_outbox_ports::require_outbox_retention_policy(&context)?;
        policy.validate()?;
        if self.config() != policy {
            return Err(PortError::conflict(
                "outbox.retention_policy_mismatch",
                "retention request does not match the configured owner policy",
            ));
        }
        let deadline_ms = context.deadline_ms.filter(|ms| *ms > 0).ok_or_else(|| {
            PortError::timeout(
                "outbox.deadline_required",
                "outbox port calls require deadline semantics",
            )
        })?;
        let deadline = relay_deadline(
            tokio::time::Instant::now(),
            std::time::Duration::from_millis(deadline_ms),
        )?;
        let report = tokio::time::timeout_at(deadline, crate::OutboxRetention::prune_once(self))
            .await
            .map_err(|_| {
                PortError::timeout(
                    "outbox.retention_deadline_exceeded",
                    "retention sweep exceeded its deadline",
                )
            })?
            .map_err(|error| match error {
                rustok_core::Error::Validation(message) => {
                    PortError::validation("outbox.retention_policy_invalid", message)
                }
                other => PortError::unavailable("outbox.retention_failed", other.to_string()),
            })?;
        let projection = rustok_outbox_ports::OutboxRetentionProjection { policy, report };
        projection.validate(&policy)?;
        Ok(projection)
    }
}

/// Host-selected native admission owner. The caller supplies the transaction;
/// the same SQL policy path is used by relay claims and standalone startup.
#[derive(Default)]
pub struct OutboxRelayAdmission;

#[async_trait]
impl rustok_outbox_ports::OutboxRelayAdmissionPort for OutboxRelayAdmission {
    type Transaction = sea_orm::DatabaseTransaction;
    async fn admit_in_tx(
        &self,
        txn: &Self::Transaction,
        context: &PortContext,
        policy: &rustok_outbox_ports::RelayConfig,
    ) -> Result<rustok_outbox_ports::RelayAdmissionEvidence, PortError> {
        use crate::relay::RelayPolicyStorage;
        require_outbox_relay_policy(context)?;
        policy.validate()?;
        let deadline_ms = context.deadline_ms.filter(|ms| *ms > 0).ok_or_else(|| {
            PortError::timeout(
                "outbox.deadline_required",
                "outbox relay admission requires deadline semantics",
            )
        })?;
        let deadline = relay_deadline(
            tokio::time::Instant::now(),
            std::time::Duration::from_millis(deadline_ms),
        )?;
        let cap = tokio::time::timeout_at(deadline, policy.verify_execution_admission_in_tx(txn))
            .await
            .map_err(|_| {
                PortError::timeout(
                    "outbox.relay_admission_deadline_exceeded",
                    "relay policy admission exceeded its deadline; caller must roll back",
                )
            })?
            .map_err(map_outbox_error)?;
        let evidence = rustok_outbox_ports::RelayAdmissionEvidence {
            policy: policy.clone(),
            cluster_max_in_flight: cap,
        };
        evidence.validate(policy)?;
        Ok(evidence)
    }
}

/// The host-selected factory constructs the canonical native local route and
/// retention participant. Worker execution is available only through ports.
#[derive(Default)]
pub struct NativeOutboxRuntimeFactory;

impl rustok_outbox_ports::OutboxRuntimeFactory for NativeOutboxRuntimeFactory {
    type Database = sea_orm::DatabaseConnection;
    type Target = dyn rustok_core::events::EventTransport;

    fn local_relay(
        &self,
        db: &Self::Database,
        target: std::sync::Arc<Self::Target>,
        policy: &rustok_outbox_ports::RelayConfig,
    ) -> Result<rustok_outbox_ports::LocalRelayRuntime, PortError> {
        policy.validate()?;
        let route = rustok_outbox_ports::LOCAL_OUTBOX_ROUTE;
        let relay = crate::OutboxRelay::new(db.clone(), target)
            .with_delivery_route(route)
            .with_config(policy.clone());
        Ok(rustok_outbox_ports::LocalRelayRuntime {
            route: route.into(),
            policy: policy.clone(),
            relay: std::sync::Arc::new(relay),
        })
    }

    fn retention(
        &self,
        db: &Self::Database,
        policy: rustok_outbox_ports::OutboxRetentionConfig,
    ) -> Result<rustok_outbox_ports::SharedOutboxRetentionPort, PortError> {
        policy.validate()?;
        Ok(std::sync::Arc::new(
            crate::OutboxRetention::new(db.clone()).with_config(policy),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortErrorKind;
    use std::time::Duration;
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
}
