use std::{fmt, time::Duration};

use rustok_api::AuthPrincipalKind;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, QueryResult, Statement, TransactionTrait,
};
use uuid::Uuid;

use super::{
    keyring,
    keyring_schedule_audit_publication::{
        CommentsTcpDelegationScheduleAuditCanonicalPublication,
        CommentsTcpDelegationScheduleAuditCanonicalWriteError,
        SharedCommentsTcpDelegationScheduleAuditCanonicalWriter,
    },
    keyring_schedule_persistence_postgres as postgres,
    keyring_schedule_persistence_postgres_audit as postgres_audit,
    keyring_schedule_trigger as trigger,
};

pub const COMMENTS_TCP_DELEGATION_SCHEDULE_AUDIT_HANDOFF_MAX_CLAIM_SECONDS: u64 = 300;

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum CommentsTcpDelegationScheduleAuditHandoffError {
    #[error("conflict")]
    Conflict,
    #[error("unavailable")]
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommentsTcpDelegationScheduleAuditHandoffClaim {
    request_id: Uuid,
    claim_token: Uuid,
    attempt_count: i64,
}

impl CommentsTcpDelegationScheduleAuditHandoffClaim {
    pub fn request_id(&self) -> Uuid {
        self.request_id
    }

    pub fn claim_token(&self) -> Uuid {
        self.claim_token
    }

    pub fn attempt_count(&self) -> i64 {
        self.attempt_count
    }
}

#[derive(Clone)]
pub struct PostgresCommentsTcpDelegationScheduleAuditCanonicalHandoff {
    database: DatabaseConnection,
    control_plane_tenant_id: Uuid,
    writer: SharedCommentsTcpDelegationScheduleAuditCanonicalWriter,
    claim_ttl_seconds: i64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct StoredAuditHandoffRecord {
    audit_schema_version: i16,
    request_id: Uuid,
    state_key: String,
    event_type: String,
    occurred_at_unix_ms: i64,
    actor_id: Uuid,
    principal_kind: String,
    operation: String,
    source: String,
    previous_generation: i64,
    candidate_generation: i64,
    outcome: String,
    canonical_envelope_id: Option<Uuid>,
    published: bool,
    claim_token: Option<Uuid>,
    claim_attempt_count: i64,
    claim_active: bool,
    dead_lettered: bool,
}

impl PostgresCommentsTcpDelegationScheduleAuditCanonicalHandoff {
    pub fn new(
        database: DatabaseConnection,
        control_plane_tenant_id: Uuid,
        writer: SharedCommentsTcpDelegationScheduleAuditCanonicalWriter,
        claim_ttl: Duration,
    ) -> std::result::Result<Self, String> {
        if database.get_database_backend() != DbBackend::Postgres {
            return Err(
                "Comments schedule audit canonical handoff requires PostgreSQL".to_string(),
            );
        }
        if control_plane_tenant_id.is_nil() {
            return Err(
                "Comments schedule audit canonical handoff requires a non-nil control-plane tenant ID"
                    .to_string(),
            );
        }
        let claim_ttl_seconds = claim_ttl.as_secs();
        if claim_ttl_seconds == 0
            || claim_ttl_seconds > COMMENTS_TCP_DELEGATION_SCHEDULE_AUDIT_HANDOFF_MAX_CLAIM_SECONDS
            || claim_ttl != Duration::from_secs(claim_ttl_seconds)
        {
            return Err(format!(
                "Comments schedule audit canonical handoff claim TTL must be a whole second in 1..={COMMENTS_TCP_DELEGATION_SCHEDULE_AUDIT_HANDOFF_MAX_CLAIM_SECONDS}"
            ));
        }
        let claim_ttl_seconds = i64::try_from(claim_ttl_seconds).map_err(|_| {
            "Comments schedule audit canonical handoff claim TTL is out of range".to_string()
        })?;
        Ok(Self {
            database,
            control_plane_tenant_id,
            writer,
            claim_ttl_seconds,
        })
    }

    /// Claims one retry-ready, non-terminal Blog audit row under the same
    /// explicit attempt budget as the background handoff worker. There is no
    /// unbounded shortcut around source dead letters or deferred retries.
    pub async fn claim_next(
        &self,
        max_attempts: u32,
    ) -> std::result::Result<
        Option<CommentsTcpDelegationScheduleAuditHandoffClaim>,
        CommentsTcpDelegationScheduleAuditHandoffError,
    > {
        self.claim_next_retry_ready(max_attempts).await
    }

    /// Writes the canonical event and marks the exact Blog audit row published
    /// in one caller transaction. The source claim token and attempt count fence
    /// stale workers. Exact terminal replay returns the stored envelope UUID.
    #[tracing::instrument(
        skip(self),
        fields(request_id = %claim.request_id, claim_token = %claim.claim_token),
        err
    )]
    pub async fn publish_claimed(
        &self,
        claim: CommentsTcpDelegationScheduleAuditHandoffClaim,
    ) -> std::result::Result<Uuid, CommentsTcpDelegationScheduleAuditHandoffError> {
        validate_claim(claim)?;
        let transaction = self.database.begin().await.map_err(unavailable)?;
        let row = transaction
            .query_one_raw(read_for_publish_statement(claim.request_id))
            .await
            .map_err(unavailable)?;
        let Some(row) = row else {
            if let Err(rollback_err) = transaction.rollback().await {
                tracing::warn!(%rollback_err, "failed to rollback schedule audit handoff transaction on missing record");
            }
            return Err(CommentsTcpDelegationScheduleAuditHandoffError::Conflict);
        };
        // The locked query evaluates wall-clock lease activity only after the
        // row lock is obtained. PostgreSQL NOW() is the transaction start and
        // would let an expired claimant publish after waiting for a lock.
        let stored = StoredAuditHandoffRecord::from_row(&row)?;

        if stored.is_exact_terminal() {
            if let Err(rollback_err) = transaction.rollback().await {
                tracing::warn!(%rollback_err, "failed to rollback schedule audit handoff transaction on terminal match");
            }
            return Ok(claim.request_id);
        }
        if stored.has_invalid_terminal_pair() {
            if let Err(rollback_err) = transaction.rollback().await {
                tracing::warn!(%rollback_err, "failed to rollback schedule audit handoff transaction on invalid terminal pair");
            }
            return Err(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable);
        }
        if !stored.matches_claim(claim) {
            if let Err(rollback_err) = transaction.rollback().await {
                tracing::warn!(%rollback_err, "failed to rollback schedule audit handoff transaction on claim mismatch");
            }
            return Err(CommentsTcpDelegationScheduleAuditHandoffError::Conflict);
        }

        let publication = stored.publication(self.control_plane_tenant_id)?;
        let canonical_envelope_id = match self
            .writer
            .write_once_in_transaction(&transaction, &publication)
            .await
        {
            Ok(envelope_id) if envelope_id == claim.request_id => envelope_id,
            Ok(_) => {
                if let Err(rollback_err) = transaction.rollback().await {
                    tracing::warn!(%rollback_err, "failed to rollback schedule audit handoff transaction on envelope mismatch");
                }
                return Err(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable);
            }
            Err(error) => {
                let mapped = map_writer_error(error);
                if let Err(rollback_err) = transaction.rollback().await {
                    tracing::warn!(%rollback_err, "failed to rollback schedule audit handoff transaction on write error");
                }
                return Err(mapped);
            }
        };

        // Recheck against a fresh database clock after the transactional write;
        // an expired attempt rolls back both the canonical event and source mark.
        let updated = transaction
            .execute_raw(mark_published_statement(claim))
            .await
            .map_err(unavailable)?
            .rows_affected();
        if updated != 1 {
            if let Err(rollback_err) = transaction.rollback().await {
                tracing::warn!(%rollback_err, "failed to rollback schedule audit handoff transaction on optimistic update conflict");
            }
            return Err(CommentsTcpDelegationScheduleAuditHandoffError::Conflict);
        }

        match transaction.commit().await {
            Ok(()) => Ok(canonical_envelope_id),
            Err(error) => {
                tracing::warn!(error = %error, request_id = %claim.request_id, "Comments schedule audit publication commit acknowledgement was ambiguous");
                self.reconcile_publication(claim.request_id).await
            }
        }
    }

    /// Convenience entrypoint that preserves the caller's bounded retry policy.
    #[tracing::instrument(skip(self), err)]
    pub async fn publish_next(
        &self,
        max_attempts: u32,
    ) -> std::result::Result<Option<Uuid>, CommentsTcpDelegationScheduleAuditHandoffError> {
        let Some(claim) = self.claim_next(max_attempts).await? else {
            return Ok(None);
        };
        self.publish_claimed(claim).await.map(Some)
    }

    async fn reconcile_claim(
        &self,
        claim_token: Uuid,
    ) -> std::result::Result<
        CommentsTcpDelegationScheduleAuditHandoffClaim,
        CommentsTcpDelegationScheduleAuditHandoffError,
    > {
        let row = self
            .database
            .query_one_raw(read_claim_statement(claim_token))
            .await
            .map_err(unavailable)?
            .ok_or(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable)?;
        let request_id: Uuid = row.try_get("", "request_id").map_err(unavailable)?;
        let attempt_count: i64 = row
            .try_get("", "handoff_attempt_count")
            .map_err(unavailable)?;
        let claim_active: bool = row.try_get("", "claim_active").map_err(unavailable)?;
        let claim = CommentsTcpDelegationScheduleAuditHandoffClaim {
            request_id,
            claim_token,
            attempt_count,
        };
        validate_claim(claim)?;
        if !claim_active {
            return Err(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable);
        }
        Ok(claim)
    }

    async fn reconcile_publication(
        &self,
        request_id: Uuid,
    ) -> std::result::Result<Uuid, CommentsTcpDelegationScheduleAuditHandoffError> {
        let row = self
            .database
            .query_one_raw(read_publication_statement(request_id))
            .await
            .map_err(unavailable)?
            .ok_or(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable)?;
        let canonical_envelope_id: Option<Uuid> = row
            .try_get("", "canonical_envelope_id")
            .map_err(unavailable)?;
        let published: bool = row.try_get("", "published").map_err(unavailable)?;
        if published && canonical_envelope_id == Some(request_id) {
            Ok(request_id)
        } else {
            Err(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable)
        }
    }
}

impl fmt::Debug for PostgresCommentsTcpDelegationScheduleAuditCanonicalHandoff {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PostgresCommentsTcpDelegationScheduleAuditCanonicalHandoff")
            .field("database", &"[CONFIGURED]")
            .field("control_plane_tenant_id", &self.control_plane_tenant_id)
            .field("writer", &"[CONFIGURED]")
            .field("claim_ttl_seconds", &self.claim_ttl_seconds)
            .finish()
    }
}

impl StoredAuditHandoffRecord {
    fn from_row(
        row: &QueryResult,
    ) -> std::result::Result<Self, CommentsTcpDelegationScheduleAuditHandoffError> {
        Ok(Self {
            audit_schema_version: row
                .try_get("", "audit_schema_version")
                .map_err(unavailable)?,
            request_id: row.try_get("", "request_id").map_err(unavailable)?,
            state_key: row.try_get("", "state_key").map_err(unavailable)?,
            event_type: row.try_get("", "event_type").map_err(unavailable)?,
            occurred_at_unix_ms: row
                .try_get("", "occurred_at_unix_ms")
                .map_err(unavailable)?,
            actor_id: row.try_get("", "actor_id").map_err(unavailable)?,
            principal_kind: row.try_get("", "principal_kind").map_err(unavailable)?,
            operation: row.try_get("", "operation").map_err(unavailable)?,
            source: row.try_get("", "source").map_err(unavailable)?,
            previous_generation: row
                .try_get("", "previous_generation")
                .map_err(unavailable)?,
            candidate_generation: row
                .try_get("", "candidate_generation")
                .map_err(unavailable)?,
            outcome: row.try_get("", "outcome").map_err(unavailable)?,
            canonical_envelope_id: row
                .try_get("", "canonical_envelope_id")
                .map_err(unavailable)?,
            published: row.try_get("", "published").map_err(unavailable)?,
            claim_token: row
                .try_get("", "handoff_claim_token")
                .map_err(unavailable)?,
            claim_attempt_count: row
                .try_get("", "handoff_attempt_count")
                .map_err(unavailable)?,
            claim_active: row.try_get("", "claim_active").map_err(unavailable)?,
            dead_lettered: row.try_get("", "dead_lettered").map_err(unavailable)?,
        })
    }

    fn is_exact_terminal(&self) -> bool {
        self.published
            && self.canonical_envelope_id == Some(self.request_id)
            && self.claim_token.is_none()
            && !self.dead_lettered
    }

    fn has_invalid_terminal_pair(&self) -> bool {
        (self.published && self.dead_lettered)
            || self.published != self.canonical_envelope_id.is_some()
            || self
                .canonical_envelope_id
                .is_some_and(|envelope_id| envelope_id != self.request_id)
    }

    fn matches_claim(&self, claim: CommentsTcpDelegationScheduleAuditHandoffClaim) -> bool {
        !self.published
            && self.canonical_envelope_id.is_none()
            && self.claim_token == Some(claim.claim_token)
            && self.claim_attempt_count == claim.attempt_count
            && self.claim_active
            && !self.dead_lettered
    }

    fn publication(
        &self,
        control_plane_tenant_id: Uuid,
    ) -> std::result::Result<
        CommentsTcpDelegationScheduleAuditCanonicalPublication,
        CommentsTcpDelegationScheduleAuditHandoffError,
    > {
        if self.audit_schema_version
            != i16::try_from(
                postgres_audit::COMMENTS_TCP_DELEGATION_SCHEDULE_POSTGRES_AUDIT_SCHEMA_VERSION,
            )
            .map_err(unavailable)?
            || self.request_id.is_nil()
            || self.actor_id.is_nil()
            || self.state_key != postgres::COMMENTS_TCP_DELEGATION_SCHEDULE_POSTGRES_STATE_KEY
            || self.event_type
                != postgres_audit::COMMENTS_TCP_DELEGATION_SCHEDULE_POSTGRES_AUDIT_EVENT_TYPE
            || self.occurred_at_unix_ms <= 0
            || self.previous_generation <= 0
            || self.candidate_generation <= self.previous_generation
            || self.outcome != "replacement_succeeded"
        {
            return Err(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable);
        }
        let principal_kind = principal_kind_from_text(self.principal_kind.as_str())
            .ok_or(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable)?;
        let operation = operation_from_text(self.operation.as_str())
            .ok_or(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable)?;
        let source = source_from_text(self.source.as_str())
            .ok_or(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable)?;
        CommentsTcpDelegationScheduleAuditCanonicalPublication::new(
            control_plane_tenant_id,
            self.request_id,
            self.actor_id,
            principal_kind,
            operation,
            source,
            u64::try_from(self.occurred_at_unix_ms).map_err(unavailable)?,
            u64::try_from(self.previous_generation).map_err(unavailable)?,
            u64::try_from(self.candidate_generation).map_err(unavailable)?,
        )
        .map_err(unavailable)
    }
}

fn validate_claim(
    claim: CommentsTcpDelegationScheduleAuditHandoffClaim,
) -> std::result::Result<(), CommentsTcpDelegationScheduleAuditHandoffError> {
    if claim.request_id.is_nil() || claim.claim_token.is_nil() || claim.attempt_count <= 0 {
        return Err(CommentsTcpDelegationScheduleAuditHandoffError::Unavailable);
    }
    Ok(())
}

fn decode_claim(
    row: &QueryResult,
    claim_token: Uuid,
) -> std::result::Result<
    CommentsTcpDelegationScheduleAuditHandoffClaim,
    CommentsTcpDelegationScheduleAuditHandoffError,
> {
    let claim = CommentsTcpDelegationScheduleAuditHandoffClaim {
        request_id: row.try_get("", "request_id").map_err(unavailable)?,
        claim_token,
        attempt_count: row
            .try_get("", "handoff_attempt_count")
            .map_err(unavailable)?,
    };
    validate_claim(claim)?;
    Ok(claim)
}

const fn map_writer_error(
    error: CommentsTcpDelegationScheduleAuditCanonicalWriteError,
) -> CommentsTcpDelegationScheduleAuditHandoffError {
    match error {
        CommentsTcpDelegationScheduleAuditCanonicalWriteError::Conflict => {
            CommentsTcpDelegationScheduleAuditHandoffError::Conflict
        }
        CommentsTcpDelegationScheduleAuditCanonicalWriteError::Unavailable => {
            CommentsTcpDelegationScheduleAuditHandoffError::Unavailable
        }
    }
}

fn unavailable(error: impl fmt::Display) -> CommentsTcpDelegationScheduleAuditHandoffError {
    tracing::error!(error = %error, "Comments schedule audit canonical handoff is unavailable");
    CommentsTcpDelegationScheduleAuditHandoffError::Unavailable
}

fn principal_kind_from_text(value: &str) -> Option<AuthPrincipalKind> {
    match value {
        "direct_user" => Some(AuthPrincipalKind::DirectUser),
        "service" => Some(AuthPrincipalKind::Service),
        _ => None,
    }
}

fn operation_from_text(
    value: &str,
) -> Option<trigger::CommentsTcpDelegationScheduleTriggerOperation> {
    match value {
        "reload_file" => Some(trigger::CommentsTcpDelegationScheduleTriggerOperation::ReloadFile),
        "replace_host_schedule" => {
            Some(trigger::CommentsTcpDelegationScheduleTriggerOperation::ReplaceHostSchedule)
        }
        _ => None,
    }
}

fn source_from_text(value: &str) -> Option<keyring::CommentsTcpDelegationKeyringSource> {
    match value {
        "host_provided" => Some(keyring::CommentsTcpDelegationKeyringSource::HostProvided),
        "file" => Some(keyring::CommentsTcpDelegationKeyringSource::File),
        _ => None,
    }
}

fn read_claim_statement(claim_token: Uuid) -> Statement {
    Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!(
            "SELECT request_id, handoff_attempt_count, \
                    COALESCE(handoff_claim_expires_at > clock_timestamp(), FALSE) AS claim_active \
             FROM {table} \
             WHERE handoff_claim_token = $1 \
               AND published_at IS NULL \
               AND canonical_envelope_id IS NULL",
            table = postgres_audit::COMMENTS_TCP_DELEGATION_SCHEDULE_POSTGRES_AUDIT_OUTBOX_TABLE,
        ),
        vec![claim_token.into()],
    )
}

fn read_for_publish_statement(request_id: Uuid) -> Statement {
    Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!(
            "WITH locked AS MATERIALIZED ( \
                 SELECT audit_schema_version, request_id, state_key, event_type, \
                        occurred_at_unix_ms, actor_id, principal_kind, operation, source, \
                        previous_generation, candidate_generation, outcome, \
                        canonical_envelope_id, published_at IS NOT NULL AS published, \
                        handoff_dead_lettered_at IS NOT NULL AS dead_lettered, \
                        handoff_claim_token, handoff_attempt_count, handoff_claim_expires_at \
                 FROM {table} WHERE request_id = $1 FOR UPDATE \
             ) \
             SELECT locked.*, \
                    COALESCE(handoff_claim_expires_at > clock_timestamp(), FALSE) AS claim_active \
             FROM locked",
            table = postgres_audit::COMMENTS_TCP_DELEGATION_SCHEDULE_POSTGRES_AUDIT_OUTBOX_TABLE,
        ),
        vec![request_id.into()],
    )
}

fn mark_published_statement(claim: CommentsTcpDelegationScheduleAuditHandoffClaim) -> Statement {
    Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!(
            "WITH observed AS MATERIALIZED (SELECT clock_timestamp() AS checked_at) \
             UPDATE {table} \
             SET canonical_envelope_id = request_id, \
                 published_at = observed.checked_at, \
                 handoff_claim_token = NULL, \
                 handoff_claim_expires_at = NULL \
             FROM observed \
             WHERE request_id = $1 \
               AND published_at IS NULL \
               AND canonical_envelope_id IS NULL \
               AND handoff_claim_token = $2 \
               AND handoff_attempt_count = $3 \
               AND handoff_claim_expires_at > observed.checked_at \
               AND handoff_dead_lettered_at IS NULL",
            table = postgres_audit::COMMENTS_TCP_DELEGATION_SCHEDULE_POSTGRES_AUDIT_OUTBOX_TABLE,
        ),
        vec![
            claim.request_id.into(),
            claim.claim_token.into(),
            claim.attempt_count.into(),
        ],
    )
}

fn read_publication_statement(request_id: Uuid) -> Statement {
    Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!(
            "SELECT canonical_envelope_id, published_at IS NOT NULL AS published \
             FROM {table} WHERE request_id = $1",
            table = postgres_audit::COMMENTS_TCP_DELEGATION_SCHEDULE_POSTGRES_AUDIT_OUTBOX_TABLE,
        ),
        vec![request_id.into()],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_value_parsers_reject_unknown_contract_values() {
        assert_eq!(
            principal_kind_from_text("service"),
            Some(AuthPrincipalKind::Service)
        );
        assert!(principal_kind_from_text("delegated_user").is_none());
        assert!(operation_from_text("unknown").is_none());
        assert!(source_from_text("unknown").is_none());
    }

    #[test]
    fn claim_requires_non_nil_fencing_identity_and_positive_attempt() {
        assert!(
            validate_claim(CommentsTcpDelegationScheduleAuditHandoffClaim {
                request_id: Uuid::nil(),
                claim_token: Uuid::new_v4(),
                attempt_count: 1,
            })
            .is_err()
        );
        assert!(
            validate_claim(CommentsTcpDelegationScheduleAuditHandoffClaim {
                request_id: Uuid::new_v4(),
                claim_token: Uuid::new_v4(),
                attempt_count: 0,
            })
            .is_err()
        );
    }

    #[test]
    fn dead_letter_cannot_be_claimed_or_replayed_as_terminal_publication() {
        let request_id = Uuid::new_v4();
        let claim_token = Uuid::new_v4();
        let claim = CommentsTcpDelegationScheduleAuditHandoffClaim {
            request_id,
            claim_token,
            attempt_count: 1,
        };
        let stored = StoredAuditHandoffRecord {
            audit_schema_version: 1,
            request_id,
            state_key: String::new(),
            event_type: String::new(),
            occurred_at_unix_ms: 1,
            actor_id: Uuid::new_v4(),
            principal_kind: String::new(),
            operation: String::new(),
            source: String::new(),
            previous_generation: 1,
            candidate_generation: 2,
            outcome: String::new(),
            canonical_envelope_id: None,
            published: false,
            claim_token: Some(claim_token),
            claim_attempt_count: 1,
            claim_active: true,
            dead_lettered: false,
        };
        assert!(stored.matches_claim(claim));
        let dead = StoredAuditHandoffRecord {
            dead_lettered: true,
            ..stored.clone()
        };
        assert!(!dead.matches_claim(claim));

        let terminal = StoredAuditHandoffRecord {
            published: true,
            canonical_envelope_id: Some(request_id),
            claim_token: None,
            ..stored
        };
        assert!(terminal.is_exact_terminal());
        let impossible = StoredAuditHandoffRecord {
            dead_lettered: true,
            ..terminal
        };
        assert!(!impossible.is_exact_terminal());
        assert!(impossible.has_invalid_terminal_pair());
    }

    #[test]
    fn publication_guards_against_dead_letter_takeover() {
        let statement = read_for_publish_statement(Uuid::new_v4());
        assert!(statement.sql.contains("WITH locked AS MATERIALIZED"));
        assert!(statement.sql.contains("WHERE request_id = $1 FOR UPDATE"));
        assert!(
            statement
                .sql
                .contains("handoff_claim_expires_at > clock_timestamp()")
        );
        assert!(
            statement
                .sql
                .contains("handoff_dead_lettered_at IS NOT NULL AS dead_lettered")
        );
        let claim = CommentsTcpDelegationScheduleAuditHandoffClaim {
            request_id: Uuid::new_v4(),
            claim_token: Uuid::new_v4(),
            attempt_count: 1,
        };
        let statement = mark_published_statement(claim);
        assert!(
            statement
                .sql
                .contains("AND handoff_dead_lettered_at IS NULL")
        );
        assert!(
            statement
                .sql
                .contains("AND handoff_claim_expires_at > observed.checked_at")
        );
    }
}

#[path = "comments_provider_runtime_keyring_schedule_audit_handoff_retry_ready.rs"]
mod retry_ready;

#[cfg(test)]
#[path = "comments_provider_runtime_keyring_schedule_audit_handoff_postgres_test_support.rs"]
mod test_support;
