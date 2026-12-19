//! Acknowledged Events listener for the Auth recovery intent. No broker or
//! sender implementation lives in Auth; the host provides trusted delivery.
use std::sync::Arc;

use super::{application_clock, statement};
use async_trait::async_trait;
use rustok_core::{
    Error,
    events::{EventHandler, HandlerResult},
};
use rustok_events::{ContractEventEnvelope, ContractEventPayload, DomainEvent, EventEnvelope};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Value};
use uuid::Uuid;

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

fn unconfirmed() -> Error {
    Error::External("auth recovery email state is not confirmed".into())
}

#[async_trait]
impl EventHandler for RecoveryEmailListener {
    fn name(&self) -> &'static str {
        "auth.recovery_email"
    }

    fn handles(&self, _: &DomainEvent) -> bool {
        false
    }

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
        self.process_intent(envelope.tenant_id(), event.intent_id)
            .await
    }
}

// Pending work gets an initial Events delivery opportunity. This scan is
// restart recovery, not another queue, and never publishes another event.
const INITIAL_WAKEUP_GRACE_SECS: i64 = 30;

/// In-memory scan position only. Losing it restarts the bounded scan; the
/// durable attempt fence and due time remain exclusively in the owner row.
#[derive(Default)]
pub struct RecoveryEmailRecoveryCursor {
    after: Option<(i64, Uuid)>,
}

impl RecoveryEmailListener {
    async fn process_intent(&self, tenant: Uuid, id: Uuid) -> HandlerResult {
        match claim_recovery_email_attempt(&self.db, tenant, id)
            .await
            .map_err(|_| unconfirmed())?
        {
            RecoveryEmailClaim::Missing => Err(unconfirmed()),
            // A committed owner row retains the obligation independently of
            // transport receipt retention. The supervised recovery pass is
            // required whenever the host installs this listener.
            RecoveryEmailClaim::Waiting { .. } | RecoveryEmailClaim::InFlight => Ok(()),
            RecoveryEmailClaim::Closed(status) => {
                if status == RecoveryEmailStatus::ReconciliationRequired {
                    tracing::warn!(intent_id = %id, "Auth recovery email requires reconciliation");
                }
                Ok(())
            }
            RecoveryEmailClaim::Claimed(attempt) => {
                let outcome = self.delivery.0.deliver(&attempt).await;
                if !settle_recovery_email_attempt(&self.db, attempt, outcome)
                    .await
                    .map_err(|_| unconfirmed())?
                {
                    return Err(unconfirmed());
                }
                if outcome == RecoveryEmailOutcome::Unknown {
                    tracing::warn!(intent_id = %id, "Auth recovery email requires reconciliation");
                }
                // Only after confirmed owner settlement. In particular a
                // retryable refusal is durably scheduled in that same row.
                Ok(())
            }
        }
    }

    /// Recover at most one owner intent. An observation is not authority:
    /// the same claim/settlement service rechecks durable clock and scope.
    /// Advance the keyset even on a failed item, avoiding a hot poison row.
    /// After a complete pass restart from the beginning. No transport
    /// journal reads, extra event IDs, leases, or independent retry counters.
    pub async fn recover_one(
        &self,
        cursor: &mut RecoveryEmailRecoveryCursor,
    ) -> Result<bool, Error> {
        let backend = self.db.get_database_backend();
        if !matches!(backend, DbBackend::Postgres | DbBackend::Sqlite) {
            return Err(unconfirmed());
        }
        // Local time is only a candidate selection hint, not the clock
        // evidence used to mutate owner state or authorize an external effect.
        let now = application_clock::local_now()
            .map_err(|_| unconfirmed())?
            .timestamp();
        let mut values: Vec<Value> = vec![
            now.into(),
            now.saturating_sub(INITIAL_WAKEUP_GRACE_SECS).into(),
            now.saturating_sub(super::dispatch::ABANDONED_AFTER_SECS)
                .into(),
        ];
        let mut sql = String::from(
            "SELECT tenant_id, id, created_at FROM auth_recovery_email_intents
             WHERE ((status = 'pending' AND (created_at <= $2 OR expires_at <= $1))
                 OR (status = 'retryable_refusal' AND (next_attempt_at <= $1 OR expires_at <= $1))
                 OR (status = 'admitted' AND (attempt_started_at <= $3 OR expires_at <= $1))
                 OR (status IN ('pending', 'retryable_refusal') AND NOT EXISTS (
                     SELECT 1 FROM users u JOIN tenants t ON t.id = u.tenant_id
                     WHERE u.id = auth_recovery_email_intents.user_id
                       AND u.tenant_id = auth_recovery_email_intents.tenant_id
                       AND u.status = 'active' AND t.is_active = TRUE
                       AND u.recovery_revision = auth_recovery_email_intents.recovery_revision
                       AND (auth_recovery_email_intents.purpose = 'password_reset'
                            OR u.email_verified_at IS NULL))))",
        );
        if let Some((created, id)) = cursor.after {
            sql.push_str(" AND (created_at > $4 OR (created_at = $4 AND id > $5))");
            values.push(created.into());
            values.push(id.into());
        }
        sql.push_str(" ORDER BY created_at, id LIMIT 1");
        let Some(row) = self
            .db
            .query_one_raw(statement(backend, &sql, values))
            .await
            .map_err(|_| unconfirmed())?
        else {
            cursor.after = None;
            return Ok(false);
        };
        let tenant: Uuid = row.try_get("", "tenant_id").map_err(|_| unconfirmed())?;
        let id: Uuid = row.try_get("", "id").map_err(|_| unconfirmed())?;
        let created: i64 = row.try_get("", "created_at").map_err(|_| unconfirmed())?;
        cursor.after = Some((created, id));
        self.process_intent(tenant, id).await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recovery_email::{
        admit_recovery_email_intent,
        tests::{TestPublisher, fixture},
    };
    use rustok_core::events::TransactionalEventBus;
    use rustok_events::AuthRecoveryEmailEvent;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RefusingDelivery(AtomicUsize);

    #[async_trait]
    impl RecoveryEmailDelivery for RefusingDelivery {
        async fn deliver(&self, _: &RecoveryEmailAttempt) -> RecoveryEmailOutcome {
            self.0.fetch_add(1, Ordering::SeqCst);
            RecoveryEmailOutcome::ProvenTemporaryRefusal
        }
    }

    #[tokio::test]
    async fn transport_ack_does_not_consume_or_advance_owner_retry_budget() {
        let (db, request) = fixture().await;
        let tenant = request.tenant_id;
        let publisher = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: false,
        }));
        let id = admit_recovery_email_intent(&db, &publisher, request)
            .await
            .unwrap()
            .unwrap();
        let envelope = ContractEventEnvelope::new_with_envelope_id(
            id,
            tenant,
            None,
            AuthRecoveryEmailEvent { intent_id: id },
        )
        .unwrap();
        let delivery = Arc::new(RefusingDelivery(AtomicUsize::new(0)));
        let listener =
            RecoveryEmailListener::new(db, RecoveryEmailListenerBinding(delivery.clone()));
        for _ in 0..8 {
            assert!(listener.handle_contract(&envelope).await.is_ok());
        }
        let mut cursor = RecoveryEmailRecoveryCursor::default();
        assert!(!listener.recover_one(&mut cursor).await.unwrap());
        assert_eq!(delivery.0.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn aged_pending_intent_recovers_without_republishing_and_duplicate_event_is_safe() {
        let (db, mut request) = fixture().await;
        request.requested_at -= chrono::Duration::seconds(120);
        let tenant = request.tenant_id;
        let publisher = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: false,
        }));
        let id = admit_recovery_email_intent(&db, &publisher, request)
            .await
            .unwrap()
            .unwrap();
        let envelope = ContractEventEnvelope::new_with_envelope_id(
            id,
            tenant,
            None,
            AuthRecoveryEmailEvent { intent_id: id },
        )
        .unwrap();
        let delivery = Arc::new(UnknownDelivery(AtomicUsize::new(0)));
        let listener =
            RecoveryEmailListener::new(db, RecoveryEmailListenerBinding(delivery.clone()));
        let mut cursor = RecoveryEmailRecoveryCursor::default();
        assert!(listener.recover_one(&mut cursor).await.unwrap());
        assert!(!listener.recover_one(&mut cursor).await.unwrap());
        assert!(listener.handle_contract(&envelope).await.is_ok());
        assert_eq!(delivery.0.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn restarted_pass_handles_due_refusal_and_quarantines_abandoned_attempt() {
        let (db, mut request) = fixture().await;
        request.requested_at -= chrono::Duration::seconds(120);
        let started = request.requested_at.timestamp() + 1;
        let tenant = request.tenant_id;
        let publisher = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: false,
        }));
        let due = admit_recovery_email_intent(&db, &publisher, request.clone())
            .await
            .unwrap()
            .unwrap();
        let abandoned = admit_recovery_email_intent(&db, &publisher, request)
            .await
            .unwrap()
            .unwrap();
        for id in [due, abandoned] {
            db.execute_raw(statement(
                DbBackend::Sqlite,
                "UPDATE auth_recovery_email_intents SET status = 'admitted',
                 attempt = 1, attempt_started_at = $1 WHERE tenant_id = $2 AND id = $3",
                [Value::from(started), tenant.into(), id.into()],
            ))
            .await
            .unwrap();
        }
        db.execute_raw(statement(
            DbBackend::Sqlite,
            "UPDATE auth_recovery_email_intents SET status = 'retryable_refusal',
             settled_at = $1, next_attempt_at = $2 WHERE tenant_id = $3 AND id = $4",
            [
                Value::from(started + 1),
                Value::from(started + 31),
                tenant.into(),
                due.into(),
            ],
        ))
        .await
        .unwrap();
        let delivery = Arc::new(UnknownDelivery(AtomicUsize::new(0)));
        // No transport redelivery is required after process restart.
        let listener =
            RecoveryEmailListener::new(db.clone(), RecoveryEmailListenerBinding(delivery.clone()));
        let mut cursor = RecoveryEmailRecoveryCursor::default();
        assert!(listener.recover_one(&mut cursor).await.unwrap());
        assert!(listener.recover_one(&mut cursor).await.unwrap());
        assert!(!listener.recover_one(&mut cursor).await.unwrap());
        assert_eq!(delivery.0.load(Ordering::SeqCst), 1);
        for (id, ordinal) in [(due, 2), (abandoned, 1)] {
            let row = db.query_one_raw(statement(DbBackend::Sqlite,
                "SELECT attempt, status FROM auth_recovery_email_intents WHERE tenant_id = $1 AND id = $2",
                [tenant.into(), id.into()],
            )).await.unwrap().unwrap();
            assert_eq!(row.try_get::<i32>("", "attempt").unwrap(), ordinal);
            assert_eq!(
                row.try_get::<String>("", "status").unwrap(),
                "reconciliation_required"
            );
        }
    }

    #[tokio::test]
    async fn recovery_cancels_newly_ineligible_work_without_waiting_for_retry_or_initial_grace() {
        let (db, request) = fixture().await;
        let tenant = request.tenant_id;
        let publisher = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: false,
        }));
        let pending = admit_recovery_email_intent(&db, &publisher, request.clone())
            .await
            .unwrap()
            .unwrap();
        let retry = admit_recovery_email_intent(&db, &publisher, request)
            .await
            .unwrap()
            .unwrap();
        let envelope = ContractEventEnvelope::new_with_envelope_id(
            retry,
            tenant,
            None,
            AuthRecoveryEmailEvent { intent_id: retry },
        )
        .unwrap();
        let delivery = Arc::new(RefusingDelivery(AtomicUsize::new(0)));
        let listener =
            RecoveryEmailListener::new(db.clone(), RecoveryEmailListenerBinding(delivery.clone()));
        assert!(listener.handle_contract(&envelope).await.is_ok());
        db.execute_unprepared("UPDATE tenants SET is_active = FALSE")
            .await
            .unwrap();
        let mut cursor = RecoveryEmailRecoveryCursor::default();
        assert!(listener.recover_one(&mut cursor).await.unwrap());
        assert!(listener.recover_one(&mut cursor).await.unwrap());
        assert!(!listener.recover_one(&mut cursor).await.unwrap());
        assert_eq!(delivery.0.load(Ordering::SeqCst), 1);
        for id in [pending, retry] {
            assert!(matches!(
                claim_recovery_email_attempt(&db, tenant, id).await.unwrap(),
                RecoveryEmailClaim::Closed(RecoveryEmailStatus::Cancelled)
            ));
        }
    }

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
        let publisher = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: false,
        }));
        let id = admit_recovery_email_intent(&db, &publisher, request)
            .await
            .unwrap()
            .unwrap();
        let envelope = ContractEventEnvelope::new_with_envelope_id(
            id,
            tenant,
            None,
            AuthRecoveryEmailEvent { intent_id: id },
        )
        .unwrap();
        let delivery = Arc::new(UnknownDelivery(AtomicUsize::new(0)));
        let listener =
            RecoveryEmailListener::new(db, RecoveryEmailListenerBinding(delivery.clone()));
        assert!(listener.handle_contract(&envelope).await.is_ok());
        assert!(listener.handle_contract(&envelope).await.is_ok());
        assert_eq!(delivery.0.load(Ordering::SeqCst), 1);
    }
}
