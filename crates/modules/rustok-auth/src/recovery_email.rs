//! Durable recovery email admission. The host supplies the selected Events
//! publisher. No transport configuration or credential is retained here.
use chrono::{DateTime, Duration, Utc};
use rustok_api::locale::RuntimeLocale;
use rustok_core::events::TransactionalEventBus;
use rustok_events::{AuthRecoveryEmailEvent, ContractEventEnvelope};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement,
    TransactionTrait, Value,
};
use uuid::Uuid;

use crate::{application_clock, lock_active_auth_tenant};

mod consumer;
mod dispatch;
mod reconciliation;
pub use consumer::{
    RecoveryEmailDelivery, RecoveryEmailListener, RecoveryEmailListenerBinding,
    RecoveryEmailRecoveryCursor,
};
pub use dispatch::{
    RecoveryEmailAttempt, RecoveryEmailClaim, RecoveryEmailOutcome, RecoveryEmailStatus,
    claim_recovery_email_attempt, settle_recovery_email_attempt,
};
pub use reconciliation::{
    RecoveryEmailReconciliation, RecoveryEmailReconciliationDecision,
    RecoveryEmailReconciliationReceipt, reconcile_recovery_email_attempt,
};

pub const PASSWORD_RESET_TOKEN_TTL_SECS: u64 = 15 * 60;
pub const EMAIL_VERIFICATION_TOKEN_TTL_SECS: u64 = 24 * 60 * 60;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryEmailPurpose {
    PasswordReset,
    EmailVerification,
}

impl RecoveryEmailPurpose {
    fn as_str(self) -> &'static str {
        match self {
            Self::PasswordReset => "password_reset",
            Self::EmailVerification => "email_verification",
        }
    }

    fn ttl_seconds(self) -> i64 {
        match self {
            Self::PasswordReset => PASSWORD_RESET_TOKEN_TTL_SECS as i64,
            Self::EmailVerification => EMAIL_VERIFICATION_TOKEN_TTL_SECS as i64,
        }
    }
}

/// Trusted in-process input, not a public transport DTO. The host captures
/// requested_at with Auth's application clock before the subject lookup.
#[derive(Clone, Debug)]
pub struct RecoveryEmailRequest {
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub recovery_revision: i64,
    pub purpose: RecoveryEmailPurpose,
    pub locale: RuntimeLocale,
    pub requested_at: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RecoveryEmailAdmissionError {
    #[error("invalid recovery email admission")]
    Invalid,
    #[error("recovery email storage or clock unavailable")]
    Unavailable,
    #[error("recovery email event publication not confirmed")]
    Publication,
    #[error("recovery email transaction commit not confirmed")]
    CommitUnconfirmed,
}

use RecoveryEmailAdmissionError as Failure;

fn statement(backend: DbBackend, sql: &str, values: impl IntoIterator<Item = Value>) -> Statement {
    // SQL and placeholder positions are fixed owner literals.
    let sql = if backend == DbBackend::Sqlite {
        sql.replace('$', "?")
    } else {
        sql.to_owned()
    };
    Statement::from_sql_and_values(backend, sql, values)
}

/// Atomically admit one intent and publish its opaque event. An inactive,
/// missing, expired or changed subject (or already-verified mailbox) returns
/// None. The caller must retain the generic public response and rate limits.
/// Not selected by production callers until consumer and retention gates pass.
pub async fn admit_recovery_email_intent(
    db: &DatabaseConnection,
    events: &TransactionalEventBus,
    request: RecoveryEmailRequest,
) -> Result<Option<Uuid>, RecoveryEmailAdmissionError> {
    if request.tenant_id.is_nil()
        || request.user_id.is_nil()
        || request.recovery_revision < 0
        || request.requested_at.timestamp() < 0
        || !matches!(
            db.get_database_backend(),
            DbBackend::Postgres | DbBackend::Sqlite
        )
    {
        return Err(Failure::Invalid);
    }
    let deadline = request
        .requested_at
        .checked_add_signed(Duration::seconds(request.purpose.ttl_seconds()))
        .ok_or(Failure::Invalid)?
        .timestamp();
    let observed = application_clock::admit_now(db)
        .await
        .map_err(|_| Failure::Unavailable)?;
    if request.requested_at > observed {
        return Err(Failure::Invalid);
    }
    if observed.timestamp() >= deadline {
        return Ok(None);
    }

    let tx = db.begin().await.map_err(|_| Failure::Unavailable)?;
    match admit_on(&tx, events, &request, deadline).await {
        Ok(Some(id)) => {
            // Never replay an uncertain commit.
            tx.commit().await.map_err(|_| Failure::CommitUnconfirmed)?;
            Ok(Some(id))
        }
        Ok(None) => {
            tx.rollback().await.map_err(|_| Failure::Unavailable)?;
            Ok(None)
        }
        Err(error) => {
            tx.rollback().await.map_err(|_| Failure::Unavailable)?;
            Err(error)
        }
    }
}

async fn admit_on(
    tx: &DatabaseTransaction,
    events: &TransactionalEventBus,
    request: &RecoveryEmailRequest,
    deadline: i64,
) -> Result<Option<Uuid>, RecoveryEmailAdmissionError> {
    if !lock_active_auth_tenant(tx, request.tenant_id)
        .await
        .map_err(|_| Failure::Unavailable)?
    {
        return Ok(None);
    }
    let backend = tx.get_database_backend();
    // Tenant -> user -> intent -> Events. SQLite already holds its writer.
    let select = if backend == DbBackend::Postgres {
        "SELECT recovery_revision, email_verified_at IS NOT NULL AS verified FROM users
         WHERE tenant_id = $1 AND id = $2 AND status = 'active'
           AND EXISTS (SELECT 1 FROM tenants WHERE id = $1 AND is_active = TRUE) FOR UPDATE"
    } else {
        "SELECT recovery_revision, email_verified_at IS NOT NULL AS verified FROM users
         WHERE tenant_id = $1 AND id = $2 AND status = 'active'
           AND EXISTS (SELECT 1 FROM tenants WHERE id = $1 AND is_active = 1)"
    };
    let subject_values: [Value; 2] = [request.tenant_id.into(), request.user_id.into()];
    let Some(user) = tx
        .query_one_raw(statement(backend, select, subject_values.clone()))
        .await
        .map_err(|_| Failure::Unavailable)?
    else {
        return Ok(None);
    };
    if !eligible(&user, request)? {
        return Ok(None);
    }
    let now = application_clock::verified_now(tx)
        .await
        .map_err(|_| Failure::Unavailable)?;
    if now < request.requested_at || now.timestamp() >= deadline {
        return Ok(None);
    }

    let id = rustok_core::generate_id();
    let values: [Value; 8] = [
        id.into(),
        request.tenant_id.into(),
        request.user_id.into(),
        request.purpose.as_str().into(),
        request.recovery_revision.into(),
        request.locale.as_str().into(),
        request.requested_at.timestamp().into(),
        deadline.into(),
    ];
    let inserted = tx
        .execute_raw(statement(
            backend,
            "INSERT INTO auth_recovery_email_intents
         (id, tenant_id, user_id, purpose, recovery_revision, locale, created_at, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            values.clone(),
        ))
        .await
        .map_err(|_| Failure::Unavailable)?;
    if inserted.rows_affected() != 1 {
        return Err(Failure::Unavailable);
    }

    let envelope = ContractEventEnvelope::new_with_envelope_id(
        id,
        request.tenant_id,
        None,
        AuthRecoveryEmailEvent { intent_id: id },
    )
    .map_err(|_| Failure::Publication)?;
    let published = events
        .publish_contract_once_in_tx(tx, envelope)
        .await
        .map_err(|_| Failure::Publication)?;
    if published != id {
        return Err(Failure::Publication);
    }
    // Verify retained state after the final owner/event write, not the
    // INSERT RETURNING projection (which can precede AFTER triggers).
    let retained = tx
        .query_one_raw(statement(
            backend,
            "SELECT id FROM auth_recovery_email_intents WHERE id = $1
           AND tenant_id = $2 AND user_id = $3 AND purpose = $4
           AND recovery_revision = $5 AND locale = $6 AND created_at = $7 AND expires_at = $8
           AND status = 'pending' AND attempt = 0 AND attempt_started_at IS NULL
           AND settled_at IS NULL AND next_attempt_at IS NULL",
            values,
        ))
        .await
        .map_err(|_| Failure::Unavailable)?;
    let current = tx
        .query_one_raw(statement(backend, select, subject_values))
        .await
        .map_err(|_| Failure::Unavailable)?;
    let subject_retained = match current {
        Some(row) => eligible(&row, request)?,
        None => false,
    };
    if retained.is_none() || !subject_retained {
        return Err(Failure::Unavailable);
    }
    if application_clock::verified_now(tx)
        .await
        .map_err(|_| Failure::Unavailable)?
        .timestamp()
        >= deadline
    {
        return Ok(None);
    }
    Ok(Some(id))
}

fn eligible(row: &sea_orm::QueryResult, request: &RecoveryEmailRequest) -> Result<bool, Failure> {
    let revision: i64 = row
        .try_get("", "recovery_revision")
        .map_err(|_| Failure::Unavailable)?;
    let verified: bool = row
        .try_get("", "verified")
        .map_err(|_| Failure::Unavailable)?;
    Ok(revision == request.recovery_revision
        && !(request.purpose == RecoveryEmailPurpose::EmailVerification && verified))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::events::{ContractEventWriteOnceError, EventTransport, ReliabilityLevel};
    use rustok_events::EventEnvelope;
    use sea_orm::Database;
    use sea_orm_migration::SchemaManager;
    use std::{any::Any, sync::Arc};

    // Test-only transactional publisher: simulate refusal after writing the
    // event to the same transaction. Production uses only the host-selected
    // Events runtime, never this fixture.
    pub(super) struct TestPublisher {
        pub(super) refuse_after_write: bool,
    }

    #[async_trait::async_trait]
    impl EventTransport for TestPublisher {
        async fn publish(&self, _: EventEnvelope) -> rustok_core::Result<()> {
            Err(rustok_core::Error::Validation(
                "unexpected nontransactional publish".into(),
            ))
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::Outbox
        }

        fn supports_transactional_writes(&self) -> bool {
            true
        }

        fn as_any(&self) -> &dyn Any {
            self
        }

        async fn write_contract_once_in_transaction(
            &self,
            tx: &DatabaseTransaction,
            envelope: ContractEventEnvelope,
        ) -> Result<Uuid, ContractEventWriteOnceError> {
            let id = envelope.id();
            let wire = serde_json::to_string(&envelope)
                .map_err(|_| ContractEventWriteOnceError::Unavailable)?;
            tx.execute_raw(statement(
                tx.get_database_backend(),
                "INSERT INTO test_recovery_events (id, wire) VALUES ($1, $2)",
                [id.into(), wire.into()],
            ))
            .await
            .map_err(|_| ContractEventWriteOnceError::Unavailable)?;
            if self.refuse_after_write {
                return Err(ContractEventWriteOnceError::Unavailable);
            }
            Ok(id)
        }
    }

    pub(super) async fn fixture() -> (DatabaseConnection, RecoveryEmailRequest) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for sql in [
            "CREATE TABLE tenants (id UUID PRIMARY KEY, is_active BOOLEAN NOT NULL, updated_at TEXT)",
            "CREATE TABLE users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, status TEXT NOT NULL, recovery_revision BIGINT NOT NULL, email_verified_at TEXT)",
            "CREATE TABLE test_recovery_events (id UUID PRIMARY KEY, wire TEXT NOT NULL)",
        ] {
            db.execute_unprepared(sql).await.unwrap();
        }
        let manager = SchemaManager::new(&db);
        for name in [
            "m20261126_000062_create_auth_application_clock",
            "m20261213_000001_create_auth_recovery_email_intents",
            "m20261213_000002_guard_auth_recovery_email_attempts",
            "m20261213_000003_reconcile_auth_recovery_email_attempts",
            "m20261213_000004_fence_recovery_email_retention",
        ] {
            let migration = crate::migrations::migrations()
                .into_iter()
                .find(|migration| migration.name() == name)
                .unwrap();
            migration.up(&manager).await.unwrap();
        }
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        db.execute_raw(statement(
            DbBackend::Sqlite,
            "INSERT INTO tenants (id, is_active) VALUES ($1, 1)",
            [tenant_id.into()],
        ))
        .await
        .unwrap();
        db.execute_raw(statement(DbBackend::Sqlite,
            "INSERT INTO users (id, tenant_id, status, recovery_revision) VALUES ($1, $2, 'active', 7)",
            [user_id.into(), tenant_id.into()])).await.unwrap();
        let request = RecoveryEmailRequest {
            tenant_id,
            user_id,
            recovery_revision: 7,
            purpose: RecoveryEmailPurpose::PasswordReset,
            locale: RuntimeLocale::new("ru-RU").unwrap(),
            requested_at: application_clock::admit_now(&db).await.unwrap(),
        };
        (db, request)
    }

    async fn count(db: &DatabaseConnection, table: &str) -> i64 {
        db.query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            format!("SELECT COUNT(*) AS total FROM {table}"),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "total")
        .unwrap()
    }

    #[tokio::test]
    async fn admission_commits_intent_and_event_or_rolls_back_both() {
        let (db, request) = fixture().await;
        let refusing = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: true,
        }));
        assert_eq!(
            admit_recovery_email_intent(&db, &refusing, request.clone()).await,
            Err(Failure::Publication),
        );
        assert_eq!(count(&db, "auth_recovery_email_intents").await, 0);
        assert_eq!(count(&db, "test_recovery_events").await, 0);

        let publisher = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: false,
        }));
        let id = admit_recovery_email_intent(&db, &publisher, request.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(count(&db, "auth_recovery_email_intents").await, 1);
        assert_eq!(count(&db, "test_recovery_events").await, 1);
        let row = db
            .query_one_raw(statement(
                DbBackend::Sqlite,
                "SELECT i.created_at, i.expires_at, i.status, e.wire
             FROM auth_recovery_email_intents i JOIN test_recovery_events e ON i.id = e.id
             WHERE i.id = $1",
                [id.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<i64>("", "created_at").unwrap(),
            request.requested_at.timestamp()
        );
        assert_eq!(
            row.try_get::<i64>("", "expires_at").unwrap(),
            request.requested_at.timestamp() + PASSWORD_RESET_TOKEN_TTL_SECS as i64
        );
        assert_eq!(row.try_get::<String>("", "status").unwrap(), "pending");
        let wire: String = row.try_get("", "wire").unwrap();
        let envelope: ContractEventEnvelope = serde_json::from_str(&wire).unwrap();
        assert_eq!(envelope.id(), id);
        assert_eq!(envelope.tenant_id(), request.tenant_id);
        assert_eq!(envelope.actor_id(), None);
        assert!(envelope.payload().unwrap().requires_module_delivery());
    }

    #[tokio::test]
    async fn stale_wrong_tenant_verified_and_expired_requests_do_not_publish() {
        let (db, request) = fixture().await;
        let publisher = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: false,
        }));
        let mut stale = request.clone();
        stale.recovery_revision += 1;
        let mut foreign = request.clone();
        foreign.tenant_id = Uuid::new_v4();
        let mut expired = request.clone();
        expired.requested_at -= Duration::seconds(PASSWORD_RESET_TOKEN_TTL_SECS as i64);
        let mut verified = request;
        verified.purpose = RecoveryEmailPurpose::EmailVerification;
        db.execute_unprepared("UPDATE users SET email_verified_at = '2026-01-01T00:00:00Z'")
            .await
            .unwrap();
        for denied in [stale, foreign, expired, verified] {
            assert_eq!(
                admit_recovery_email_intent(&db, &publisher, denied)
                    .await
                    .unwrap(),
                None
            );
        }
        assert_eq!(count(&db, "auth_recovery_email_intents").await, 0);
        assert_eq!(count(&db, "test_recovery_events").await, 0);
    }
}
