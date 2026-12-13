//! Acknowledged Events listener for the Auth recovery intent. No broker or
//! sender implementation lives in Auth; the host provides trusted delivery.
use std::sync::Arc;

use async_trait::async_trait;
use rustok_core::{Error, events::{EventHandler, HandlerResult}};
use rustok_events::{ContractEventEnvelope, ContractEventPayload, DomainEvent, EventEnvelope};
use sea_orm::DatabaseConnection;

use super::{
    RecoveryEmailAttempt, RecoveryEmailClaim, RecoveryEmailOutcome, RecoveryEmailStatus,
    claim_recovery_email_attempt, settle_recovery_email_attempt,
};

#[async_trait]
pub trait RecoveryEmailDelivery: Send + Sync {
    /// Await one bounded delivery in the caller task. Only proven refusals
    /// permit retry; ambiguous failure must return Unknown. The adapter
    /// revalidates account, attempt and JWT eligibility before the effect.
    async fn deliver(&self, attempt: &RecoveryEmailAttempt) -> RecoveryEmailOutcome;
}

#[derive(Clone)]
pub struct RecoveryEmailListenerBinding(pub Arc<dyn RecoveryEmailDelivery>);

pub struct RecoveryEmailListener {
    db: DatabaseConnection,
    delivery: RecoveryEmailListenerBinding,
}

impl RecoveryEmailListener {
    pub fn new(db: DatabaseConnection, delivery: RecoveryEmailListenerBinding) -> Self {
        Self { db, delivery }
    }
}

fn deferred() -> Error {
    Error::External("auth recovery email requires a later wakeup".into())
}

fn unconfirmed() -> Error {
    Error::External("auth recovery email state is not confirmed".into())
}

#[async_trait]
impl EventHandler for RecoveryEmailListener {
    fn name(&self) -> &'static str { "auth.recovery_email" }

    fn handles(&self, _: &DomainEvent) -> bool { false }

    async fn handle(&self, _: &EventEnvelope) -> HandlerResult {
        Err(unconfirmed())
    }

    fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
        matches!(payload, ContractEventPayload::AuthRecoveryEmail(_))
    }

    async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> HandlerResult {
        let ContractEventPayload::AuthRecoveryEmail(event) =
            envelope.payload().map_err(|_| unconfirmed())?
        else {
            return Err(unconfirmed());
        };
        match claim_recovery_email_attempt(&self.db, envelope.tenant_id(), event.intent_id)
            .await.map_err(|_| unconfirmed())?
        {
            RecoveryEmailClaim::Missing => Err(unconfirmed()),
            RecoveryEmailClaim::Waiting { .. } | RecoveryEmailClaim::InFlight => Err(deferred()),
            RecoveryEmailClaim::Closed(status) => {
                if status == RecoveryEmailStatus::ReconciliationRequired {
                    tracing::warn!(intent_id = %event.intent_id, "Auth recovery email requires reconciliation");
                }
                Ok(())
            }
            RecoveryEmailClaim::Claimed(attempt) => {
                let outcome = self.delivery.0.deliver(&attempt).await;
                if !settle_recovery_email_attempt(&self.db, attempt, outcome)
                    .await.map_err(|_| unconfirmed())?
                {
                    return Err(unconfirmed());
                }
                match outcome {
                    // Do not ACK an unresolved retry; the final transport
                    // defer/recovery admission is still required.
                    RecoveryEmailOutcome::ProvenTemporaryRefusal => Err(deferred()),
                    RecoveryEmailOutcome::Unknown => {
                        tracing::warn!(intent_id = %event.intent_id, "Auth recovery email requires reconciliation");
                        Ok(())
                    }
                    _ => Ok(()),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery_email::{admit_recovery_email_intent, tests::{fixture, TestPublisher}};
    use rustok_core::events::TransactionalEventBus;
    use rustok_events::AuthRecoveryEmailEvent;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct UnknownDelivery(AtomicUsize);

    #[async_trait]
    impl RecoveryEmailDelivery for UnknownDelivery {
        async fn deliver(&self, _: &RecoveryEmailAttempt) -> RecoveryEmailOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            RecoveryEmailOutcome::Unknown
        }
    }

    #[tokio::test]
    async fn duplicate_event_does_not_replay_unknown_smtp_effect() {
        let (db, request) = fixture().await;
        let tenant = request.tenant_id;
        let publisher = TransactionalEventBus::new(Arc::new(TestPublisher { refuse_after_write: false }));
        let id = admit_recovery_email_intent(&db, &publisher, request).await.unwrap().unwrap();
        let envelope = ContractEventEnvelope::new_with_envelope_id(
            id, tenant, None, AuthRecoveryEmailEvent { intent_id: id },
        ).unwrap();
        let delivery = Arc::new(UnknownDelivery(AtomicUsize::new(0)));
        let listener = RecoveryEmailListener::new(db, RecoveryEmailListenerBinding(delivery.clone()));
        assert!(listener.handle_contract(&envelope).await.is_ok());
        assert!(listener.handle_contract(&envelope).await.is_ok());
        assert_eq!(delivery.0.load(Ordering::SeqCst), 1);
    }
}
