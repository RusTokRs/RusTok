//! Backup-owned independent recovery control storage and Core registration.
//! The serving module never executes archive I/O or grants serving.
#![doc = include_str!("../CRATE_API.md")]

#[cfg(feature = "graphql")]
pub mod graphql;
#[cfg(feature = "operator-read")]
mod operator;
#[cfg(feature = "operator-read")]
pub use operator::BackupReader;
#[cfg(feature = "operator-read")]
mod operator_restore;
#[cfg(feature = "operator-read")]
pub use operator_restore::BackupRestoreReader;
#[cfg(feature = "operator-control")]
mod operator_schedule;
#[cfg(feature = "operator-control")]
pub use operator_schedule::BackupScheduleManager;
#[cfg(feature = "operator-control")]
mod operator_manual;
#[cfg(feature = "operator-control")]
pub use operator_manual::BackupManualCaptureManager;
pub use rustok_backup_ports as ports;

mod manual;
pub use manual::{ManualCaptureIntent, ManualCaptureRequest, ManualCaptureState};
mod module;
pub use module::BackupModule;
mod catalog;
mod retention;
pub use retention::{
    ArchiveHold, HoldPage, HoldReason, HoldRelease, HoldRequest, RetentionEntry, RetentionPolicy,
    RetentionReview,
};
mod publication;
pub use publication::{CapturePublication, CaptureSource, CaptureStart, ScheduledCaptureRequest};
mod writer_drain;
pub use writer_drain::{
    DockerWriter, WriterDrainPlan, WriterDrainStatus, WriterOperationGuard, WriterReconcileRequest,
    WriterReconciliation,
};
mod schedule;
pub use schedule::{
    BackupSchedule, CaptureClaim, CaptureOrigin, ClaimOutcome, ScheduleChange, ScheduleStatus,
};
mod vault;
pub use catalog::{
    ArchiveFacts, ArchiveOwnerDeclaration, ArchivePage, ArchivePassport, ArchiveRecord,
};
pub use vault::{ArchiveCopy, VaultPin};

use rustok_core::migrations::{
    RESTORED_DATABASE_OBSERVATION_SQL, RestoredDatabaseIdentity, valid_isolated_database,
};
use sea_orm::{
    AccessMode, ConnectionTrait, Database, DatabaseConnection, DatabaseTransaction, DbBackend,
    IsolationLevel, QueryResult, Statement, TransactionTrait, Value,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum LedgerError {
    #[error("independent Backup control configuration is missing or invalid")]
    Configuration,
    #[error("Backup control database is not the pinned private independent database")]
    Placement,
    #[error("Backup control database must be empty before explicit initialization")]
    AlreadyInitialized,
    #[error("Backup recovery target claim schema is already initialized")]
    RecoveryClaimsAlreadyInitialized,
    #[error("Backup recovery target claim schema requires explicit initialization")]
    RecoveryClaimsNotInitialized,
    #[error("Backup catalog is already initialized")]
    CatalogAlreadyInitialized,
    #[error("Backup retention schema is already initialized")]
    RetentionAlreadyInitialized,
    #[error("Backup schedule schema is already initialized")]
    ScheduleAlreadyInitialized,
    #[error("Backup manual request schema is already initialized")]
    ManualRequestsAlreadyInitialized,
    #[error("Backup manual claim schema is already initialized")]
    ManualClaimsAlreadyInitialized,
    #[error("invalid Backup identity or evidence")]
    Invalid,
    #[error("recovery operation does not exist")]
    Missing,
    #[error("isolated target database is already claimed by another recovery operation")]
    RecoveryTargetClaimed,
    #[error("Backup evidence conflicts with the immutable record")]
    Conflict,
    #[error("required previous recovery phase is not recorded")]
    Prerequisite,
    #[error("Backup control database operation failed")]
    Database(#[from] sea_orm::DbErr),
}

type Result<T> = std::result::Result<T, LedgerError>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlDatabasePin {
    pub database: String,
    pub identity: RestoredDatabaseIdentity,
}

/// Credentials never derive from restored data and are never serialized.
pub struct ControlDatabaseConfig {
    url: String,
    pin: ControlDatabasePin,
}

impl ControlDatabaseConfig {
    pub fn from_env() -> Result<Self> {
        let get = |name| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
                .ok_or(LedgerError::Configuration)
        };
        Self::new(
            get("RUSTOK_BACKUP_CONTROL_DATABASE_URL")?,
            ControlDatabasePin {
                database: get("RUSTOK_BACKUP_CONTROL_DATABASE")?,
                identity: RestoredDatabaseIdentity {
                    system_identifier: get("RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER")?,
                    database_oid: get("RUSTOK_BACKUP_CONTROL_DATABASE_OID")?
                        .parse()
                        .map_err(|_| LedgerError::Configuration)?,
                },
            },
        )
    }

    pub fn new(url: String, pin: ControlDatabasePin) -> Result<Self> {
        if !(url.starts_with("postgres://") || url.starts_with("postgresql://"))
            || !valid_control_name(&pin.database)
            || pin.identity.validate().is_err()
        {
            return Err(LedgerError::Configuration);
        }
        Ok(Self { url, pin })
    }
}

fn valid_control_name(name: &str) -> bool {
    name.len() <= 63
        && name
            .strip_prefix("rustok_backup_control_")
            .is_some_and(|suffix| !suffix.is_empty())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryOperationBinding {
    pub operation_id: Uuid,
    pub actor_id: Uuid,
    pub reviewed_request_sha256: String,
    pub archive_sha256: String,
    pub target_release_receipt_digest: String,
    pub target_database: String,
    pub target_identity: RestoredDatabaseIdentity,
}

impl RecoveryOperationBinding {
    fn validate(&self, control: &ControlDatabasePin) -> Result<()> {
        if self.operation_id.is_nil()
            || self.actor_id.is_nil()
            || !valid_sha256(&self.reviewed_request_sha256)
            || !valid_sha256(&self.archive_sha256)
            || !self
                .target_release_receipt_digest
                .strip_prefix("sha256:")
                .is_some_and(valid_sha256)
            || !valid_isolated_database(&self.target_database)
            || self.target_identity.validate().is_err()
        {
            return Err(LedgerError::Invalid);
        }
        // The control store must not be any database on the restored cluster.
        if self.target_identity.system_identifier == control.identity.system_identifier {
            return Err(LedgerError::Placement);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryPhase {
    Reviewed,
    Migrated,
    Verified,
}

impl RecoveryPhase {
    fn ordinal(self) -> i16 {
        match self {
            Self::Reviewed => 1,
            Self::Migrated => 2,
            Self::Verified => 3,
        }
    }
    fn from_ordinal(value: i16) -> Result<Self> {
        match value {
            1 => Ok(Self::Reviewed),
            2 => Ok(Self::Migrated),
            3 => Ok(Self::Verified),
            _ => Err(LedgerError::Invalid),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryEvent {
    pub phase: RecoveryPhase,
    pub evidence_sha256: String,
    pub recorded_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryOperation {
    pub binding: RecoveryOperationBinding,
    pub events: Vec<RecoveryEvent>,
    pub serving_authorized: bool,
}

/// Only trusted execution adapters may call mutation methods after validating
/// the signed evidence. This ledger records hashes, never grants authority.
pub struct RecoveryLedger {
    db: DatabaseConnection,
    pin: ControlDatabasePin,
}

const SCHEMA: &str = r#"
CREATE SCHEMA backup_control;
CREATE TABLE backup_control.operations (
  operation_id uuid PRIMARY KEY, actor_id uuid NOT NULL,
  reviewed_request_sha256 text NOT NULL CHECK (reviewed_request_sha256 ~ '^[0-9a-f]{64}$'),
  archive_sha256 text NOT NULL CHECK (archive_sha256 ~ '^[0-9a-f]{64}$'),
  target_release_receipt_digest text NOT NULL CHECK (target_release_receipt_digest ~ '^sha256:[0-9a-f]{64}$'),
  target_database text NOT NULL, target_system_identifier text NOT NULL,
  target_database_oid bigint NOT NULL CHECK (target_database_oid BETWEEN 1 AND 4294967295)
);
CREATE TABLE backup_control.events (
  operation_id uuid NOT NULL REFERENCES backup_control.operations(operation_id),
  phase smallint NOT NULL CHECK (phase BETWEEN 1 AND 3),
  preceding_phase smallint GENERATED ALWAYS AS (CASE WHEN phase > 1 THEN (phase - 1)::smallint ELSE NULL END) STORED,
  evidence_sha256 text NOT NULL CHECK (evidence_sha256 ~ '^[0-9a-f]{64}$'),
  recorded_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
  PRIMARY KEY (operation_id, phase),
  FOREIGN KEY (operation_id, preceding_phase) REFERENCES backup_control.events(operation_id, phase)
);
CREATE FUNCTION backup_control.reject_mutation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  RAISE EXCEPTION 'Backup recovery journal is append-only';
END $$;
CREATE TRIGGER immutable_backup_operation BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.operations
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
CREATE TRIGGER immutable_backup_event BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.events
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
"#;

// One canonical additive claim definition for fresh initialization and
// explicit upgrades of independently provisioned existing ledgers.
const RECOVERY_CLAIM_SCHEMA: &str = "ALTER TABLE backup_control.operations ADD CONSTRAINT recovery_target_incarnation_unique UNIQUE (target_system_identifier, target_database_oid)";

fn stmt(sql: &str, values: impl IntoIterator<Item = Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

async fn verify_pin(connection: &impl ConnectionTrait, pin: &ControlDatabasePin) -> Result<()> {
    if connection.get_database_backend() != DbBackend::Postgres {
        return Err(LedgerError::Placement);
    }
    let row = connection
        .query_one_raw(stmt(RESTORED_DATABASE_OBSERVATION_SQL, []))
        .await?
        .ok_or(LedgerError::Placement)?;
    if row.try_get::<String>("", "database")? != pin.database
        || row.try_get::<String>("", "system_identifier")? != pin.identity.system_identifier
        || row.try_get::<i64>("", "database_oid")? != i64::from(pin.identity.database_oid)
        || !row.try_get::<bool>("", "non_superuser")?
        || !row.try_get::<bool>("", "owned")?
        || !row.try_get::<bool>("", "public_denied")?
    {
        return Err(LedgerError::Placement);
    }
    Ok(())
}

// The exact constraint, rather than just an index name, is part of the
// independent recovery admission boundary. A same-named partial, invalid,
// deferrable or differently keyed index is not a physical target claim.
async fn recovery_claims_ready(connection: &impl ConnectionTrait) -> Result<bool> {
    let row = connection
        .query_one_raw(stmt(
            r#"SELECT EXISTS (
                SELECT 1 FROM pg_catalog.pg_constraint c
                JOIN pg_catalog.pg_index i ON i.indexrelid = c.conindid
                WHERE c.conrelid = 'backup_control.operations'::regclass
                  AND c.conname = 'recovery_target_incarnation_unique'
                  AND c.contype = 'u' AND c.convalidated AND NOT c.condeferrable
                  AND i.indrelid = c.conrelid AND i.indisunique AND i.indimmediate
                  AND i.indisvalid AND i.indisready AND i.indislive
                  AND i.indnkeyatts = 2 AND i.indpred IS NULL AND i.indexprs IS NULL
                  AND c.conkey = ARRAY[
                    (SELECT attnum FROM pg_catalog.pg_attribute
                     WHERE attrelid = c.conrelid AND attname = 'target_system_identifier' AND attnotnull AND NOT attisdropped),
                    (SELECT attnum FROM pg_catalog.pg_attribute
                     WHERE attrelid = c.conrelid AND attname = 'target_database_oid' AND attnotnull AND NOT attisdropped)
                  ]::smallint[]
            ) AS ready"#,
            [],
        ))
        .await?
        .ok_or(LedgerError::Placement)?;
    Ok(row.try_get("", "ready")?)
}

async fn require_recovery_claims(connection: &impl ConnectionTrait) -> Result<()> {
    if recovery_claims_ready(connection).await? {
        Ok(())
    } else {
        Err(LedgerError::RecoveryClaimsNotInitialized)
    }
}

impl RecoveryLedger {
    /// Explicitly initialize only the empty independent provisioned DB.
    pub async fn initialize(config: ControlDatabaseConfig) -> Result<Self> {
        let db = Database::connect(config.url.as_str()).await?;
        let tx = db.begin().await?;
        verify_pin(&tx, &config.pin).await?;
        // Concurrent initializations are serialized; no IF NOT EXISTS fallback.
        tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
        let row = tx.query_one_raw(stmt("SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname NOT IN ('pg_catalog','information_schema','public') AND nspname !~ '^pg_(toast|temp)_?') OR EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public') AS occupied", [])).await?.ok_or(LedgerError::Placement)?;
        if row.try_get::<bool>("", "occupied")? {
            tx.rollback().await?;
            return Err(LedgerError::AlreadyInitialized);
        }
        tx.execute_unprepared(SCHEMA).await?;
        tx.execute_unprepared(RECOVERY_CLAIM_SCHEMA).await?;
        require_recovery_claims(&tx).await?;
        tx.commit().await?;
        Ok(Self {
            db,
            pin: config.pin,
        })
    }

    /// Opens the existing pinned control database, never creates schema.
    pub async fn connect(config: ControlDatabaseConfig) -> Result<Self> {
        let db = Database::connect(config.url.as_str()).await?;
        let tx = db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        verify_pin(&tx, &config.pin).await?;
        // Fail closed on absent ledger schema, even with valid placement.
        tx.query_one_raw(stmt("SELECT 1 FROM backup_control.operations LIMIT 1", []))
            .await?;
        tx.query_one_raw(stmt("SELECT 1 FROM backup_control.events LIMIT 1", []))
            .await?;
        tx.commit().await?;
        Ok(Self {
            db,
            pin: config.pin,
        })
    }

    /// Explicit offline additive upgrade of a pre-claim independent ledger.
    /// Never merges, deletes or rewrites historical operations. If two
    /// historical operations claim the same physical incarnation, refuse
    /// without changing the schema; an operator must reconcile externally.
    pub async fn initialize_recovery_claims(&self) -> Result<()> {
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::ReadCommitted),
                Some(AccessMode::ReadWrite),
            )
            .await?;
        let outcome: Result<()> = async {
            verify_pin(&tx, &self.pin).await?;
            tx.execute_unprepared("SET LOCAL lock_timeout = '3s'; SET LOCAL statement_timeout = '30s'").await?;
            // Block all competing writers during validation and index creation.
            // The transaction keeps the same physical schema until commit.
            tx.execute_unprepared("LOCK TABLE backup_control.operations IN ACCESS EXCLUSIVE MODE").await?;
            if recovery_claims_ready(&tx).await? {
                return Err(LedgerError::RecoveryClaimsAlreadyInitialized);
            }
            let row = tx.query_one_raw(stmt(
                "SELECT EXISTS (SELECT 1 FROM backup_control.operations GROUP BY target_system_identifier, target_database_oid HAVING count(*) > 1) AS conflicting",
                [],
            )).await?.ok_or(LedgerError::Placement)?;
            if row.try_get::<bool>("", "conflicting")? {
                return Err(LedgerError::Conflict);
            }
            tx.execute_unprepared(RECOVERY_CLAIM_SCHEMA).await?;
            require_recovery_claims(&tx).await
        }.await;
        schedule::finish_tx(tx, outcome).await
    }

    /// Read-only connectivity and initialized schema diagnostic. No claims,
    /// liveness of the worker, successful backup, or serving authority inferred.
    pub(crate) async fn probe_control_schema(&self) -> Result<()> {
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let outcome: Result<()> = async {
            verify_pin(&tx, &self.pin).await?;
            for table in [
                "operations",
                "events",
                "archives",
                "vaults",
                "archive_copies",
                "archive_holds",
                "archive_hold_releases",
                "schedule_revisions",
                "schedule_claims",
                "schedule_abandonments",
                "schedule_capture_starts",
                "schedule_publications",
                "capture_writer_drains",
                "capture_writer_drain_events",
                "writer_reconciliation_intents",
                "writer_reconciliation_completions",
            ] {
                tx.query_one_raw(stmt(
                    &format!("SELECT 1 FROM backup_control.{table} LIMIT 1"),
                    [],
                ))
                .await?;
            }
            require_recovery_claims(&tx).await
        }
        .await;
        match outcome {
            Ok(()) => {
                tx.commit().await?;
                Ok(())
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    pub async fn begin(&self, binding: &RecoveryOperationBinding) -> Result<RecoveryEvent> {
        self.append(
            binding,
            RecoveryPhase::Reviewed,
            None,
            &binding.reviewed_request_sha256,
        )
        .await
    }

    pub async fn record_migrated(
        &self,
        binding: &RecoveryOperationBinding,
        completion_sha256: &str,
    ) -> Result<RecoveryEvent> {
        self.append(
            binding,
            RecoveryPhase::Migrated,
            Some(&binding.reviewed_request_sha256),
            completion_sha256,
        )
        .await
    }

    pub async fn record_verified(
        &self,
        binding: &RecoveryOperationBinding,
        completion_sha256: &str,
        verification_sha256: &str,
    ) -> Result<RecoveryEvent> {
        self.append(
            binding,
            RecoveryPhase::Verified,
            Some(completion_sha256),
            verification_sha256,
        )
        .await
    }

    async fn append(
        &self,
        binding: &RecoveryOperationBinding,
        phase: RecoveryPhase,
        predecessor: Option<&str>,
        evidence: &str,
    ) -> Result<RecoveryEvent> {
        binding.validate(&self.pin)?;
        if !valid_sha256(evidence) || predecessor.is_some_and(|digest| !valid_sha256(digest)) {
            return Err(LedgerError::Invalid);
        }
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::ReadCommitted),
                Some(AccessMode::ReadWrite),
            )
            .await?;
        let result: Result<RecoveryEvent> = async {
            verify_pin(&tx, &self.pin).await?;
            // Take the normal write-compatible table lock before checking the
            // constraint. An administrator cannot remove the claim gate
            // between this check and the insertion.
            tx.execute_unprepared("LOCK TABLE backup_control.operations IN ROW EXCLUSIVE MODE").await?;
            require_recovery_claims(&tx).await?;
            let newly_reserved = if phase == RecoveryPhase::Reviewed {
                tx.execute_raw(stmt("INSERT INTO backup_control.operations(operation_id,actor_id,reviewed_request_sha256,archive_sha256,target_release_receipt_digest,target_database,target_system_identifier,target_database_oid) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING", [
                    binding.operation_id.into(), binding.actor_id.into(), binding.reviewed_request_sha256.clone().into(), binding.archive_sha256.clone().into(),
                    binding.target_release_receipt_digest.clone().into(), binding.target_database.clone().into(), binding.target_identity.system_identifier.clone().into(), i64::from(binding.target_identity.database_oid).into(),
                ])).await?.rows_affected() == 1
            } else {
                false
            };
            let current = load_binding(&tx, binding.operation_id, true).await?.ok_or(
                if phase == RecoveryPhase::Reviewed {
                    // Unique physical target already belongs to a different
                    // operation. Never replace it, even after verification.
                    LedgerError::RecoveryTargetClaimed
                } else {
                    LedgerError::Missing
                }
            )?;
            if current != *binding { return Err(LedgerError::Conflict); }
            // The operation row is locked. Validate the entire existing
            // history before even an exact retry, not only the immediate
            // predecessor. An empty existing claim is not a fresh claim.
            let events = load_recovery_events(&tx, &current, newly_reserved).await?;
            let index = usize::from(phase.ordinal() as u16) - 1;
            if let Some(digest) = predecessor {
                let previous = index.checked_sub(1).and_then(|prior| events.get(prior)).ok_or(LedgerError::Prerequisite)?;
                if previous.evidence_sha256 != digest { return Err(LedgerError::Conflict); }
            }
            if let Some(existing) = events.get(index) {
                if existing.evidence_sha256 != evidence { return Err(LedgerError::Conflict); }
                return Ok(existing.clone());
            }
            tx.execute_raw(stmt("INSERT INTO backup_control.events(operation_id,phase,evidence_sha256) VALUES ($1,$2,$3)", [
                binding.operation_id.into(), phase.ordinal().into(), evidence.to_owned().into(),
            ])).await?;
            let persisted = load_recovery_events(&tx, &current, false).await?;
            let added = persisted.get(index).ok_or(LedgerError::Missing)?;
            if persisted.len() != events.len() + 1
                || !persisted.starts_with(&events)
                || added.evidence_sha256 != evidence
            {
                return Err(LedgerError::Conflict);
            }
            Ok(added.clone())
        }.await;
        match result {
            Ok(event) => {
                tx.commit().await?;
                Ok(event)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    pub async fn status(&self, operation_id: Uuid) -> Result<Option<RecoveryOperation>> {
        if operation_id.is_nil() {
            return Err(LedgerError::Invalid);
        }
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let result: Result<Option<RecoveryOperation>> = async {
            verify_pin(&tx, &self.pin).await?;
            tx.execute_unprepared("LOCK TABLE backup_control.operations IN ACCESS SHARE MODE")
                .await?;
            require_recovery_claims(&tx).await?;
            let Some(binding) = load_binding(&tx, operation_id, false).await? else {
                return Ok(None);
            };
            binding.validate(&self.pin)?;
            let events = load_recovery_events(&tx, &binding, false).await?;
            Ok(Some(RecoveryOperation {
                binding,
                events,
                serving_authorized: false,
            }))
        }
        .await;
        schedule::finish_tx(tx, result).await
    }

    pub async fn close(self) -> Result<()> {
        self.db.close().await?;
        Ok(())
    }
}

async fn load_binding(
    tx: &DatabaseTransaction,
    id: Uuid,
    lock: bool,
) -> Result<Option<RecoveryOperationBinding>> {
    let query = if lock {
        "SELECT * FROM backup_control.operations WHERE operation_id=$1 FOR UPDATE"
    } else {
        "SELECT * FROM backup_control.operations WHERE operation_id=$1"
    };
    let Some(row) = tx.query_one_raw(stmt(query, [id.into()])).await? else {
        return Ok(None);
    };
    Ok(Some(RecoveryOperationBinding {
        operation_id: row.try_get("", "operation_id")?,
        actor_id: row.try_get("", "actor_id")?,
        reviewed_request_sha256: row.try_get("", "reviewed_request_sha256")?,
        archive_sha256: row.try_get("", "archive_sha256")?,
        target_release_receipt_digest: row.try_get("", "target_release_receipt_digest")?,
        target_database: row.try_get("", "target_database")?,
        target_identity: RestoredDatabaseIdentity {
            system_identifier: row.try_get("", "target_system_identifier")?,
            database_oid: u32::try_from(row.try_get::<i64>("", "target_database_oid")?)
                .map_err(|_| LedgerError::Invalid)?,
        },
    }))
}

fn event_from_row(row: &QueryResult) -> Result<RecoveryEvent> {
    Ok(RecoveryEvent {
        phase: RecoveryPhase::from_ordinal(row.try_get("", "phase")?)?,
        evidence_sha256: row.try_get("", "evidence_sha256")?,
        recorded_at: row.try_get("", "recorded_at")?,
    })
}

/// Read the bounded, contiguous checkpoint history in the caller's
/// transaction. Only the transaction that just inserted the claim may see
/// an empty prefix; an existing empty claim requires reconciliation.
async fn load_recovery_events(
    tx: &DatabaseTransaction,
    binding: &RecoveryOperationBinding,
    newly_reserved: bool,
) -> Result<Vec<RecoveryEvent>> {
    let rows = tx.query_all_raw(stmt("SELECT phase,evidence_sha256,pg_catalog.to_char(recorded_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS recorded_at FROM backup_control.events WHERE operation_id=$1 ORDER BY phase LIMIT 4", [binding.operation_id.into()])).await?;
    let events = rows
        .into_iter()
        .map(|row| event_from_row(&row))
        .collect::<Result<Vec<_>>>()?;
    if (events.is_empty() && !newly_reserved)
        || events
            .first()
            .is_some_and(|event| event.evidence_sha256 != binding.reviewed_request_sha256)
        || events.iter().enumerate().any(|(index, event)| {
            usize::from(event.phase.ordinal() as u16) != index + 1
                || !valid_sha256(&event.evidence_sha256)
        })
    {
        return Err(LedgerError::Conflict);
    }
    Ok(events)
}
