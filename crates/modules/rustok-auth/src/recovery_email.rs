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
        || !matches!(db.get_database_backend(), DbBackend::Postgres | DbBackend::Sqlite)
    {
        return Err(Failure::Invalid);
    }
    let deadline = request.requested_at
        .checked_add_signed(Duration::seconds(request.purpose.ttl_seconds()))
        .ok_or(Failure::Invalid)?
        .timestamp();
    let observed = application_clock::admit_now(db).await.map_err(|_| Failure::Unavailable)?;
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
    if !lock_active_auth_tenant(tx, request.tenant_id).await.map_err(|_| Failure::Unavailable)? {
        return Ok(None);
    }
    let backend = tx.get_database_backend();
    // Tenant -> user -> intent -> Events. SQLite already holds its writer.
    let select = if backend == DbBackend::Postgres {
        "SELECT recovery_revision, email_verified_at IS NOT NULL AS verified FROM users
         WHERE tenant_id = $1 AND id = $2 AND status = 'active' FOR UPDATE"
    } else {
        "SELECT recovery_revision, email_verified_at IS NOT NULL AS verified FROM users
         WHERE tenant_id = $1 AND id = $2 AND status = 'active'"
    };
    let subject_values: [Value; 2] = [request.tenant_id.into(), request.user_id.into()];
    let Some(user) = tx.query_one_raw(statement(backend, select, subject_values.clone()))
        .await.map_err(|_| Failure::Unavailable)? else {
        return Ok(None);
    };
    if !eligible(&user, request)? {
        return Ok(None);
    }
    let now = application_clock::verified_now(tx).await.map_err(|_| Failure::Unavailable)?;
    if now < request.requested_at || now.timestamp() >= deadline {
        return Ok(None);
    }

    let id = rustok_core::generate_id();
    let values: [Value; 8] = [
        id.into(), request.tenant_id.into(), request.user_id.into(),
        request.purpose.as_str().into(), request.recovery_revision.into(),
        request.locale.as_str().into(), request.requested_at.timestamp().into(), deadline.into(),
    ];
    let inserted = tx.execute_raw(statement(backend,
        "INSERT INTO auth_recovery_email_intents
         (id, tenant_id, user_id, purpose, recovery_revision, locale, created_at, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)", values.clone()))
        .await.map_err(|_| Failure::Unavailable)?;
    if inserted.rows_affected() != 1 {
        return Err(Failure::Unavailable);
    }

    let envelope = ContractEventEnvelope::new_with_envelope_id(
        id, request.tenant_id, None, AuthRecoveryEmailEvent { intent_id: id },
    ).map_err(|_| Failure::Publication)?;
    let published = events.publish_contract_once_in_tx(tx, envelope)
        .await.map_err(|_| Failure::Publication)?;
    if published != id {
        return Err(Failure::Publication);
    }
    // Verify retained state after the final owner/event write, not the
    // INSERT RETURNING projection (which can precede AFTER triggers).
    let retained = tx.query_one_raw(statement(backend,
        "SELECT id FROM auth_recovery_email_intents WHERE id = $1
           AND tenant_id = $2 AND user_id = $3 AND purpose = $4
           AND recovery_revision = $5 AND locale = $6 AND created_at = $7 AND expires_at = $8
           AND status = 'pending' AND attempt = 0 AND attempt_started_at IS NULL
           AND settled_at IS NULL AND next_attempt_at IS NULL", values))
        .await.map_err(|_| Failure::Unavailable)?;
    let current = tx.query_one_raw(statement(backend, select, subject_values))
        .await.map_err(|_| Failure::Unavailable)?;
    if retained.is_none() || !match current {
        Some(row) => eligible(&row, request)?,
        None => false,
    } {
        return Err(Failure::Unavailable);
    }
    if application_clock::verified_now(tx).await.map_err(|_| Failure::Unavailable)?.timestamp() >= deadline {
        return Ok(None);
    }
    Ok(Some(id))
}

fn eligible(row: &sea_orm::QueryResult, request: &RecoveryEmailRequest) -> Result<bool, Failure> {
    let revision: i64 = row.try_get("", "recovery_revision").map_err(|_| Failure::Unavailable)?;
    let verified: bool = row.try_get("", "verified").map_err(|_| Failure::Unavailable)?;
    Ok(revision == request.recovery_revision
        && !(request.purpose == RecoveryEmailPurpose::EmailVerification && verified))
}
