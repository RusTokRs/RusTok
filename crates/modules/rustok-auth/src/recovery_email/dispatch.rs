//! Auth-owned fenced dispatch state. No SMTP or token issuance happens here.
use super::{
    Failure, RecoveryEmailAdmissionError, RecoveryEmailPurpose, application_clock,
    lock_active_auth_tenant, statement,
};
use chrono::{DateTime, Utc};
use rustok_api::locale::RuntimeLocale;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult,
    TransactionTrait, Value,
};
use uuid::Uuid;

const MAX_ATTEMPTS: i32 = 5;
const RETRY_DELAYS_SECS: [i64; 4] = [30, 60, 120, 240];

// The existing Email SMTP exchange ceiling is 30 seconds. A longer age
// permits normal preparation and settlement. This is NOT a takeover lease:
// an old attempt might still execute; only quarantine, never reclaim it.
pub(super) const ABANDONED_AFTER_SECS: i64 = 60;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryEmailStatus {
    Pending,
    Admitted,
    Accepted,
    Cancelled,
    RetryableRefusal,
    TerminalRefusal,
    ReconciliationRequired,
}

impl RecoveryEmailStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Admitted => "admitted",
            Self::Accepted => "accepted",
            Self::Cancelled => "cancelled",
            Self::RetryableRefusal => "retryable_refusal",
            Self::TerminalRefusal => "terminal_refusal",
            Self::ReconciliationRequired => "reconciliation_required",
        }
    }

    fn parse(value: &str) -> Result<Self, Failure> {
        match value {
            "pending" => Ok(Self::Pending),
            "admitted" => Ok(Self::Admitted),
            "accepted" => Ok(Self::Accepted),
            "cancelled" => Ok(Self::Cancelled),
            "retryable_refusal" => Ok(Self::RetryableRefusal),
            "terminal_refusal" => Ok(Self::TerminalRefusal),
            "reconciliation_required" => Ok(Self::ReconciliationRequired),
            _ => Err(Failure::Unavailable),
        }
    }
}

/// One non-cloneable, in-process attempt capability. Constructed only after
/// the claim commit is acknowledged. No recipient or signing secret is here.
/// The consumer must still re-admit live account, clock and JWT authority
/// immediately before SMTP and must not detach the send from this capability.
#[derive(Debug)]
pub struct RecoveryEmailAttempt {
    intent: Intent,
}

impl RecoveryEmailAttempt {
    pub fn intent_id(&self) -> Uuid {
        self.intent.id
    }
    pub fn tenant_id(&self) -> Uuid {
        self.intent.tenant_id
    }
    pub fn user_id(&self) -> Uuid {
        self.intent.user_id
    }
    pub fn purpose(&self) -> RecoveryEmailPurpose {
        self.intent.purpose
    }
    pub fn recovery_revision(&self) -> i64 {
        self.intent.recovery_revision
    }
    pub fn locale(&self) -> &RuntimeLocale {
        &self.intent.locale
    }
    pub fn expires_at(&self) -> DateTime<Utc> {
        self.intent.expires_at
    }
    pub fn ordinal(&self) -> i32 {
        self.intent.attempt
    }

    /// Exclusive upper bound for preparation and the external exchange.
    /// This is not a lease or takeover authority. Never extend token expiry
    /// or permit an exchange to run beyond the abandoned-attempt horizon.
    pub fn dispatch_deadline(&self) -> Result<DateTime<Utc>, RecoveryEmailAdmissionError> {
        let started = self.intent.attempt_started_at.ok_or(Failure::Unavailable)?;
        let cutoff = started
            .checked_add(ABANDONED_AFTER_SECS)
            .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0))
            .ok_or(Failure::Unavailable)?;
        Ok(self.expires_at().min(cutoff))
    }

    /// Last-mile owner fence observation, not a lock across the SMTP exchange.
    /// The host separately checks the signed credential and remaining budget.
    pub async fn is_current(&self, db: &DatabaseConnection) -> Result<bool, Failure> {
        check_scope(db, self.tenant_id(), self.intent_id())?;
        let now = application_clock::admit_now(db)
            .await
            .map_err(|_| Failure::Unavailable)?;
        let started = self.intent.attempt_started_at.ok_or(Failure::Unavailable)?;
        let deadline = self.dispatch_deadline()?;
        if now >= deadline || now.timestamp() < started {
            return Ok(false);
        }
        let row = db
            .query_one_raw(statement(
                db.get_database_backend(),
                "SELECT i.id FROM auth_recovery_email_intents i
             JOIN users u ON u.tenant_id = i.tenant_id AND u.id = i.user_id
             JOIN tenants t ON t.id = i.tenant_id
             WHERE i.tenant_id = $1 AND i.id = $2 AND i.status = 'admitted'
               AND i.attempt = $3 AND i.recovery_revision = $4
               AND i.user_id = $5 AND i.expires_at = $6
               AND i.attempt_started_at = $7 AND u.recovery_revision = i.recovery_revision
               AND u.status = 'active' AND t.is_active = TRUE
               AND (i.purpose = 'password_reset' OR u.email_verified_at IS NULL)",
                [
                    self.tenant_id().into(),
                    self.intent_id().into(),
                    self.ordinal().into(),
                    self.recovery_revision().into(),
                    self.user_id().into(),
                    self.expires_at().timestamp().into(),
                    self.intent.attempt_started_at.into(),
                ],
            ))
            .await
            .map_err(|_| Failure::Unavailable)?;
        let live = application_clock::local_now().map_err(|_| Failure::Unavailable)?;
        Ok(row.is_some() && live >= now && live < deadline)
    }
}

#[derive(Debug)]
pub enum RecoveryEmailClaim {
    Missing,
    Claimed(RecoveryEmailAttempt),
    /// Do not acknowledge as completed or initiate another attempt yet.
    Waiting {
        until: DateTime<Utc>,
    },
    InFlight,
    /// Includes reconciliation_required; never dispatch from this result.
    Closed(RecoveryEmailStatus),
}

/// Only the trusted delivery adapter may classify these outcomes. A generic
/// timeout, retryable transport error, lost ACK or unclassified failure is
/// Unknown, never a proof of refusal. Disabled delivery is not Accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryEmailOutcome {
    SmtpAccepted,
    ProvenTemporaryRefusal,
    ProvenPermanentRefusal,
    CancelledBeforeDispatch,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Intent {
    id: Uuid,
    tenant_id: Uuid,
    user_id: Uuid,
    purpose: RecoveryEmailPurpose,
    recovery_revision: i64,
    locale: RuntimeLocale,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
    status: RecoveryEmailStatus,
    attempt: i32,
    attempt_started_at: Option<i64>,
    settled_at: Option<i64>,
    next_attempt_at: Option<i64>,
}

fn instant(seconds: i64) -> Result<DateTime<Utc>, Failure> {
    DateTime::from_timestamp(seconds, 0).ok_or(Failure::Unavailable)
}

impl Intent {
    fn from_row(row: &QueryResult) -> Result<Self, Failure> {
        macro_rules! read {
            ($name:literal) => {
                row.try_get("", $name).map_err(|_| Failure::Unavailable)?
            };
        }
        let purpose: String = read!("purpose");
        let purpose = match purpose.as_str() {
            "password_reset" => RecoveryEmailPurpose::PasswordReset,
            "email_verification" => RecoveryEmailPurpose::EmailVerification,
            _ => return Err(Failure::Unavailable),
        };
        let locale: String = read!("locale");
        let canonical_locale = RuntimeLocale::new(&locale).map_err(|_| Failure::Unavailable)?;
        if canonical_locale.as_str() != locale {
            return Err(Failure::Unavailable);
        }
        let status: String = read!("status");
        let result = Self {
            id: read!("id"),
            tenant_id: read!("tenant_id"),
            user_id: read!("user_id"),
            purpose,
            recovery_revision: read!("recovery_revision"),
            locale: canonical_locale,
            created_at: instant(read!("created_at"))?,
            expires_at: instant(read!("expires_at"))?,
            status: RecoveryEmailStatus::parse(&status)?,
            attempt: read!("attempt"),
            attempt_started_at: read!("attempt_started_at"),
            settled_at: read!("settled_at"),
            next_attempt_at: read!("next_attempt_at"),
        };
        if result.id.is_nil()
            || result.tenant_id.is_nil()
            || result.user_id.is_nil()
            || result.recovery_revision < 0
            || result.created_at.timestamp() < 0
            || result
                .expires_at
                .signed_duration_since(result.created_at)
                .num_seconds()
                != purpose.ttl_seconds()
            || !(0..=MAX_ATTEMPTS).contains(&result.attempt)
        {
            return Err(Failure::Unavailable);
        }
        Ok(result)
    }

    fn settle(&mut self, status: RecoveryEmailStatus, now: i64, next: Option<i64>) {
        self.status = status;
        self.settled_at = Some(now);
        self.next_attempt_at = next;
    }
}

async fn read_intent(
    tx: &DatabaseTransaction,
    tenant: Uuid,
    id: Uuid,
    lock: bool,
) -> Result<Option<Intent>, Failure> {
    let backend = tx.get_database_backend();
    let suffix = if lock && backend == DbBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let sql = format!(
        "SELECT id, tenant_id, user_id, purpose, recovery_revision, locale,
                created_at, expires_at, status, attempt, attempt_started_at,
                settled_at, next_attempt_at
         FROM auth_recovery_email_intents WHERE tenant_id = $1 AND id = $2{suffix}"
    );
    tx.query_one_raw(statement(backend, &sql, [tenant.into(), id.into()]))
        .await
        .map_err(|_| Failure::Unavailable)?
        .as_ref()
        .map(Intent::from_row)
        .transpose()
}

async fn write_transition(
    tx: &DatabaseTransaction,
    previous: &Intent,
    next: &Intent,
) -> Result<(), Failure> {
    let values: [Value; 9] = [
        next.status.as_str().into(),
        next.attempt.into(),
        next.attempt_started_at.into(),
        next.settled_at.into(),
        next.next_attempt_at.into(),
        previous.tenant_id.into(),
        previous.id.into(),
        previous.status.as_str().into(),
        previous.attempt.into(),
    ];
    let changed = tx
        .execute_raw(statement(
            tx.get_database_backend(),
            "UPDATE auth_recovery_email_intents
         SET status = $1, attempt = $2, attempt_started_at = $3,
             settled_at = $4, next_attempt_at = $5
         WHERE tenant_id = $6 AND id = $7 AND status = $8 AND attempt = $9",
            values,
        ))
        .await
        .map_err(|_| Failure::Unavailable)?;
    if changed.rows_affected() != 1
        || read_intent(tx, previous.tenant_id, previous.id, false)
            .await?
            .as_ref()
            != Some(next)
    {
        return Err(Failure::Unavailable);
    }
    Ok(())
}

fn check_scope(db: &DatabaseConnection, tenant: Uuid, id: Uuid) -> Result<(), Failure> {
    if tenant.is_nil()
        || id.is_nil()
        || !matches!(
            db.get_database_backend(),
            DbBackend::Postgres | DbBackend::Sqlite
        )
    {
        return Err(Failure::Invalid);
    }
    Ok(())
}

/// Claim one due attempt by exact tenant and opaque intent. A duplicate
/// notification can observe a live attempt but cannot claim it. An expired
/// in-flight attempt is quarantined, not returned to the retry pool.
pub async fn claim_recovery_email_attempt(
    db: &DatabaseConnection,
    tenant: Uuid,
    id: Uuid,
) -> Result<RecoveryEmailClaim, RecoveryEmailAdmissionError> {
    check_scope(db, tenant, id)?;
    application_clock::admit_now(db)
        .await
        .map_err(|_| Failure::Unavailable)?;
    let tx = db.begin().await.map_err(|_| Failure::Unavailable)?;
    let result = claim_on(&tx, tenant, id).await;
    finish(tx, result).await
}

async fn claim_on(
    tx: &DatabaseTransaction,
    tenant: Uuid,
    id: Uuid,
) -> Result<RecoveryEmailClaim, Failure> {
    // Owner lock order: tenant -> subject -> intent. A denied tenant has no
    // dispatch authority; recording cancellation/quarantine is still allowed.
    let active_tenant = lock_active_auth_tenant(tx, tenant)
        .await
        .map_err(|_| Failure::Unavailable)?;
    let Some(observed) = read_intent(tx, tenant, id, false).await? else {
        return Ok(RecoveryEmailClaim::Missing);
    };
    let backend = tx.get_database_backend();
    let subject = if active_tenant {
        let suffix = if backend == DbBackend::Postgres {
            " FOR UPDATE"
        } else {
            ""
        };
        let sql = format!(
            "SELECT recovery_revision, email_verified_at IS NOT NULL AS verified
             FROM users WHERE tenant_id = $1 AND id = $2 AND status = 'active'{suffix}"
        );
        tx.query_one_raw(statement(
            backend,
            &sql,
            [tenant.into(), observed.user_id.into()],
        ))
        .await
        .map_err(|_| Failure::Unavailable)?
    } else {
        None
    };
    let Some(previous) = read_intent(tx, tenant, id, true).await? else {
        return Ok(RecoveryEmailClaim::Missing);
    };
    if previous.user_id != observed.user_id
        || previous.recovery_revision != observed.recovery_revision
    {
        return Err(Failure::Unavailable);
    }
    let eligible = match subject {
        Some(row) => {
            let revision: i64 = row
                .try_get("", "recovery_revision")
                .map_err(|_| Failure::Unavailable)?;
            let verified: bool = row
                .try_get("", "verified")
                .map_err(|_| Failure::Unavailable)?;
            revision == previous.recovery_revision
                && !(previous.purpose == RecoveryEmailPurpose::EmailVerification && verified)
        }
        None => false,
    };
    let now = application_clock::verified_now(tx)
        .await
        .map_err(|_| Failure::Unavailable)?
        .timestamp();
    let mut next = previous.clone();

    match previous.status {
        RecoveryEmailStatus::Admitted => {
            let started = previous.attempt_started_at.ok_or(Failure::Unavailable)?;
            if now < started {
                return Err(Failure::Unavailable);
            }
            if now < previous.expires_at.timestamp()
                && now.saturating_sub(started) < ABANDONED_AFTER_SECS
            {
                return Ok(RecoveryEmailClaim::InFlight);
            }
            next.settle(RecoveryEmailStatus::ReconciliationRequired, now, None);
            write_transition(tx, &previous, &next).await?;
            return Ok(RecoveryEmailClaim::Closed(next.status));
        }
        RecoveryEmailStatus::Pending | RecoveryEmailStatus::RetryableRefusal => {}
        status => return Ok(RecoveryEmailClaim::Closed(status)),
    }

    if now < previous.created_at.timestamp()
        || previous.settled_at.is_some_and(|settled| now < settled)
    {
        return Err(Failure::Unavailable);
    }
    if !eligible || now >= previous.expires_at.timestamp() {
        next.settle(RecoveryEmailStatus::Cancelled, now, None);
        write_transition(tx, &previous, &next).await?;
        return Ok(RecoveryEmailClaim::Closed(next.status));
    }
    if previous.status == RecoveryEmailStatus::RetryableRefusal {
        let due = previous.next_attempt_at.ok_or(Failure::Unavailable)?;
        if now < due {
            return Ok(RecoveryEmailClaim::Waiting {
                until: instant(due)?,
            });
        }
    }
    if previous.attempt >= MAX_ATTEMPTS {
        return Err(Failure::Unavailable);
    }

    next.status = RecoveryEmailStatus::Admitted;
    next.attempt += 1;
    next.attempt_started_at = Some(now);
    next.settled_at = None;
    next.next_attempt_at = None;
    write_transition(tx, &previous, &next).await?;
    // Expiry during a DB wait cannot authorize a new attempt. Roll back the
    // claim; a later wakeup may cancel it. A consumer must recheck after commit.
    let final_now = application_clock::verified_now(tx)
        .await
        .map_err(|_| Failure::Unavailable)?;
    let attempt = RecoveryEmailAttempt { intent: next };
    if final_now.timestamp() < now || final_now >= attempt.dispatch_deadline()? {
        return Err(Failure::Unavailable);
    }
    Ok(RecoveryEmailClaim::Claimed(attempt))
}

/// Record the known result of exactly one admitted attempt. This consumes
/// the local capability. Account deactivation, expiry or verification after
/// SMTP must not erase knowledge of acceptance. No owner locks span SMTP.
/// False means the fence is stale (including quarantine); no mutation occurs.
pub async fn settle_recovery_email_attempt(
    db: &DatabaseConnection,
    attempt: RecoveryEmailAttempt,
    outcome: RecoveryEmailOutcome,
) -> Result<bool, RecoveryEmailAdmissionError> {
    let original = attempt.intent;
    check_scope(db, original.tenant_id, original.id)?;
    application_clock::admit_now(db)
        .await
        .map_err(|_| Failure::Unavailable)?;
    let tx = db.begin().await.map_err(|_| Failure::Unavailable)?;
    let result = settle_on(&tx, &original, outcome).await;
    finish(tx, result).await
}

async fn settle_on(
    tx: &DatabaseTransaction,
    original: &Intent,
    outcome: RecoveryEmailOutcome,
) -> Result<bool, Failure> {
    // Settlement owns only the intent. It must never acquire a parent/user
    // lock after this row; it reports effects, not new credential authority.
    let Some(previous) = read_intent(tx, original.tenant_id, original.id, true).await? else {
        return Ok(false);
    };
    if previous != *original || previous.status != RecoveryEmailStatus::Admitted {
        return Ok(false);
    }
    let now = application_clock::verified_now(tx)
        .await
        .map_err(|_| Failure::Unavailable)?
        .timestamp();
    let started = previous.attempt_started_at.ok_or(Failure::Unavailable)?;
    if now < started {
        return Err(Failure::Unavailable);
    }
    let (status, due) = settlement(
        outcome,
        previous.attempt,
        now,
        previous.expires_at.timestamp(),
    );
    let mut next = previous.clone();
    next.settle(status, now, due);
    write_transition(tx, &previous, &next).await?;
    Ok(true)
}

fn settlement(
    outcome: RecoveryEmailOutcome,
    ordinal: i32,
    now: i64,
    deadline: i64,
) -> (RecoveryEmailStatus, Option<i64>) {
    use RecoveryEmailOutcome::*;
    use RecoveryEmailStatus::*;
    match outcome {
        SmtpAccepted => (Accepted, None),
        ProvenPermanentRefusal => (TerminalRefusal, None),
        CancelledBeforeDispatch => (Cancelled, None),
        Unknown => (ReconciliationRequired, None),
        ProvenTemporaryRefusal => {
            if now >= deadline {
                return (Cancelled, None);
            }
            let due = ordinal
                .checked_sub(1)
                .and_then(|index| usize::try_from(index).ok())
                .and_then(|index| RETRY_DELAYS_SECS.get(index))
                .and_then(|delay| now.checked_add(*delay))
                .filter(|due| *due < deadline);
            match due {
                Some(due) => (RetryableRefusal, Some(due)),
                None => (TerminalRefusal, None),
            }
        }
    }
}

async fn finish<T>(tx: DatabaseTransaction, result: Result<T, Failure>) -> Result<T, Failure> {
    match result {
        Ok(value) => {
            // An unconfirmed claim must not release a dispatch capability;
            // an unconfirmed settlement cannot authorize a retry.
            tx.commit().await.map_err(|_| Failure::CommitUnconfirmed)?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await.map_err(|_| Failure::Unavailable)?;
            Err(error)
        }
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
    use std::sync::Arc;

    async fn admitted_fixture() -> (DatabaseConnection, Uuid, Uuid) {
        let (db, request) = fixture().await;
        let tenant = request.tenant_id;
        let events = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: false,
        }));
        let id = admit_recovery_email_intent(&db, &events, request)
            .await
            .unwrap()
            .unwrap();
        (db, tenant, id)
    }

    async fn claim(db: &DatabaseConnection, tenant: Uuid, id: Uuid) -> RecoveryEmailAttempt {
        match claim_recovery_email_attempt(db, tenant, id).await.unwrap() {
            RecoveryEmailClaim::Claimed(attempt) => attempt,
            other => panic!("expected claimed attempt, got {other:?}"),
        }
    }

    #[test]
    fn retry_schedule_is_bounded_and_original_expiry_is_exclusive() {
        use RecoveryEmailOutcome::*;
        use RecoveryEmailStatus::*;
        for (ordinal, delay) in (1..=4).zip([30, 60, 120, 240]) {
            assert_eq!(
                settlement(ProvenTemporaryRefusal, ordinal, 100, 1000),
                (RetryableRefusal, Some(100 + delay))
            );
            assert_eq!(
                settlement(ProvenTemporaryRefusal, ordinal, 100, 100 + delay),
                (TerminalRefusal, None)
            );
        }
        assert_eq!(
            settlement(ProvenTemporaryRefusal, 5, 100, 1000),
            (TerminalRefusal, None)
        );
        assert_eq!(
            settlement(ProvenTemporaryRefusal, 1, 100, 100),
            (Cancelled, None)
        );
        assert_eq!(settlement(SmtpAccepted, 1, 100, 99), (Accepted, None));
        assert_eq!(
            settlement(Unknown, 1, 100, 99),
            (ReconciliationRequired, None)
        );
    }

    #[tokio::test]
    async fn dispatch_deadline_is_bounded_by_both_attempt_age_and_original_expiry() {
        let (db, tenant, id) = admitted_fixture().await;
        let mut attempt = claim(&db, tenant, id).await;
        let started = attempt.intent.attempt_started_at.unwrap();
        let horizon = DateTime::<Utc>::from_timestamp(started + ABANDONED_AFTER_SECS, 0).unwrap();
        assert_eq!(
            attempt.dispatch_deadline().unwrap(),
            horizon.min(attempt.expires_at())
        );
        // In-memory boundary cases only; no mutation of the committed fence.
        attempt.intent.expires_at = horizon - chrono::Duration::seconds(1);
        assert_eq!(attempt.dispatch_deadline().unwrap(), attempt.expires_at());
        attempt.intent.attempt_started_at = Some(i64::MAX);
        assert!(attempt.dispatch_deadline().is_err());
        attempt.intent.attempt_started_at = None;
        assert!(attempt.dispatch_deadline().is_err());
    }

    #[tokio::test]
    async fn duplicate_and_ambiguous_outcome_never_grant_another_attempt() {
        let (db, tenant, id) = admitted_fixture().await;
        assert!(matches!(
            claim_recovery_email_attempt(&db, Uuid::new_v4(), id)
                .await
                .unwrap(),
            RecoveryEmailClaim::Missing
        ));
        let attempt = claim(&db, tenant, id).await;
        assert_eq!(attempt.ordinal(), 1);
        assert!(matches!(
            claim_recovery_email_attempt(&db, tenant, id).await.unwrap(),
            RecoveryEmailClaim::InFlight
        ));
        assert!(
            settle_recovery_email_attempt(&db, attempt, RecoveryEmailOutcome::Unknown)
                .await
                .unwrap()
        );
        assert!(matches!(
            claim_recovery_email_attempt(&db, tenant, id).await.unwrap(),
            RecoveryEmailClaim::Closed(RecoveryEmailStatus::ReconciliationRequired)
        ));
    }

    #[tokio::test]
    async fn temporary_refusal_waits_and_stale_settlement_cannot_overwrite() {
        let (db, tenant, id) = admitted_fixture().await;
        let attempt = claim(&db, tenant, id).await;
        let old = attempt.intent.clone();
        assert!(
            settle_recovery_email_attempt(
                &db,
                attempt,
                RecoveryEmailOutcome::ProvenTemporaryRefusal
            )
            .await
            .unwrap()
        );
        assert!(matches!(
            claim_recovery_email_attempt(&db, tenant, id).await.unwrap(),
            RecoveryEmailClaim::Waiting { .. }
        ));
        let tx = db.begin().await.unwrap();
        assert!(
            !settle_on(&tx, &old, RecoveryEmailOutcome::SmtpAccepted)
                .await
                .unwrap()
        );
        tx.rollback().await.unwrap();
        assert!(matches!(
            claim_recovery_email_attempt(&db, tenant, id).await.unwrap(),
            RecoveryEmailClaim::Waiting { .. }
        ));
    }

    // Construct an already-due or abandoned attempt without sleeping or
    // modifying the application clock. All mutations obey the SQL guard.
    async fn aged_attempt_fixture() -> (DatabaseConnection, Uuid, Uuid, Intent) {
        let (db, mut request) = fixture().await;
        request.requested_at -= chrono::Duration::seconds(120);
        let started = request.requested_at.timestamp() + 1;
        let tenant = request.tenant_id;
        let events = TransactionalEventBus::new(Arc::new(TestPublisher {
            refuse_after_write: false,
        }));
        let id = admit_recovery_email_intent(&db, &events, request)
            .await
            .unwrap()
            .unwrap();
        db.execute_raw(statement(
            DbBackend::Sqlite,
            "UPDATE auth_recovery_email_intents
             SET status = 'admitted', attempt = 1, attempt_started_at = $1
             WHERE tenant_id = $2 AND id = $3",
            [Value::from(started), tenant.into(), id.into()],
        ))
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        let original = read_intent(&tx, tenant, id, false).await.unwrap().unwrap();
        tx.rollback().await.unwrap();
        (db, tenant, id, original)
    }

    #[tokio::test]
    async fn abandoned_attempt_is_quarantined_and_late_ack_cannot_reopen_it() {
        let (db, tenant, id, original) = aged_attempt_fixture().await;
        assert!(matches!(
            claim_recovery_email_attempt(&db, tenant, id).await.unwrap(),
            RecoveryEmailClaim::Closed(RecoveryEmailStatus::ReconciliationRequired)
        ));
        let tx = db.begin().await.unwrap();
        assert!(
            !settle_on(&tx, &original, RecoveryEmailOutcome::SmtpAccepted)
                .await
                .unwrap()
        );
        let retained = read_intent(&tx, tenant, id, false).await.unwrap().unwrap();
        assert_eq!(retained.attempt, 1);
        assert_eq!(retained.status, RecoveryEmailStatus::ReconciliationRequired);
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn due_explicit_refusal_increments_fence_and_rejects_old_settlement() {
        let (db, tenant, id, original) = aged_attempt_fixture().await;
        let settled = original.attempt_started_at.unwrap() + 1;
        db.execute_raw(statement(
            DbBackend::Sqlite,
            "UPDATE auth_recovery_email_intents
             SET status = 'retryable_refusal', settled_at = $1, next_attempt_at = $2
             WHERE tenant_id = $3 AND id = $4",
            [
                Value::from(settled),
                Value::from(settled + 30),
                tenant.into(),
                id.into(),
            ],
        ))
        .await
        .unwrap();
        let second = claim(&db, tenant, id).await;
        assert_eq!(second.ordinal(), 2);
        assert_eq!(second.expires_at(), original.expires_at);
        let tx = db.begin().await.unwrap();
        assert!(
            !settle_on(&tx, &original, RecoveryEmailOutcome::SmtpAccepted)
                .await
                .unwrap()
        );
        tx.rollback().await.unwrap();
        assert!(
            settle_recovery_email_attempt(&db, second, RecoveryEmailOutcome::SmtpAccepted)
                .await
                .unwrap()
        );
        assert!(matches!(
            claim_recovery_email_attempt(&db, tenant, id).await.unwrap(),
            RecoveryEmailClaim::Closed(RecoveryEmailStatus::Accepted)
        ));
    }

    #[tokio::test]
    async fn changed_account_cancels_pending_but_does_not_erase_smtp_acceptance() {
        let (db, tenant, id) = admitted_fixture().await;
        db.execute_unprepared("UPDATE users SET recovery_revision = recovery_revision + 1")
            .await
            .unwrap();
        assert!(matches!(
            claim_recovery_email_attempt(&db, tenant, id).await.unwrap(),
            RecoveryEmailClaim::Closed(RecoveryEmailStatus::Cancelled)
        ));

        let (db, tenant, id) = admitted_fixture().await;
        let attempt = claim(&db, tenant, id).await;
        db.execute_unprepared("UPDATE users SET status = 'inactive'")
            .await
            .unwrap();
        assert!(
            settle_recovery_email_attempt(&db, attempt, RecoveryEmailOutcome::SmtpAccepted)
                .await
                .unwrap()
        );
        assert!(matches!(
            claim_recovery_email_attempt(&db, tenant, id).await.unwrap(),
            RecoveryEmailClaim::Closed(RecoveryEmailStatus::Accepted)
        ));
    }
}
