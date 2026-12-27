//! Immutable actual capture start and durable copy publication evidence.

use super::schedule::{LOCK, ScheduleClaim, claim, finish_tx};
use super::{
    ConnectionTrait, LedgerError, RecoveryLedger, RestoredDatabaseIdentity, Result,
    TransactionTrait, VaultPin, stmt, valid_sha256, verify_pin,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const SCHEMA: &str = r#"
CREATE TABLE backup_control.schedule_capture_starts (
  claim_id uuid PRIMARY KEY REFERENCES backup_control.schedule_claims(claim_id),
  source_database text NOT NULL,
  source_system_identifier text NOT NULL,
  source_database_oid bigint NOT NULL CHECK (source_database_oid BETWEEN 1 AND 4294967295),
  started_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);
CREATE TABLE backup_control.schedule_publications (
  claim_id uuid PRIMARY KEY REFERENCES backup_control.schedule_capture_starts(claim_id),
  archive_sha256 text COLLATE "C" NOT NULL,
  vault_id uuid NOT NULL,
  published_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
  FOREIGN KEY(archive_sha256,vault_id) REFERENCES backup_control.archive_copies(archive_sha256,vault_id)
);
CREATE TRIGGER immutable_capture_start BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.schedule_capture_starts
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
CREATE TRIGGER immutable_schedule_publication BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.schedule_publications
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureSource {
    pub database: String,
    pub identity: RestoredDatabaseIdentity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduledCaptureRequest {
    pub claim_id: Uuid,
    pub worker_id: Uuid,
    pub revision: i64,
}

impl ScheduledCaptureRequest {
    pub fn for_worker(worker: &str, revision: i64) -> Result<Self> {
        let worker_id = Uuid::parse_str(worker).map_err(|_| LedgerError::Invalid)?;
        if worker_id.is_nil() || revision <= 0 {
            return Err(LedgerError::Invalid);
        }
        Ok(Self {
            claim_id: Uuid::new_v4(),
            worker_id,
            revision,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureStart {
    pub claim_id: Uuid,
    pub source: CaptureSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledPublication {
    pub claim_id: Uuid,
    pub archive_sha256: String,
    pub vault_id: Uuid,
    pub published_at: String,
}

pub(super) async fn load_publication(
    tx: &impl ConnectionTrait,
    id: Uuid,
) -> Result<Option<ScheduledPublication>> {
    tx.query_one_raw(stmt("SELECT claim_id,archive_sha256,vault_id,pg_catalog.to_char(published_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS published_at FROM backup_control.schedule_publications WHERE claim_id=$1",[id.into()])).await?
        .map(|row| Ok(ScheduledPublication {claim_id:row.try_get("","claim_id")?,archive_sha256:row.try_get("","archive_sha256")?,vault_id:row.try_get("","vault_id")?,published_at:row.try_get("","published_at")?})).transpose()
}

impl RecoveryLedger {
    pub async fn initialize_capture_publication(&self) -> Result<()> {
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
        let row=tx.query_one_raw(stmt("SELECT pg_catalog.to_regclass('backup_control.schedule_capture_starts') IS NOT NULL OR pg_catalog.to_regclass('backup_control.schedule_publications') IS NOT NULL AS occupied",[])).await?.ok_or(LedgerError::Placement)?;
        if row.try_get::<bool>("", "occupied")? {
            tx.rollback().await?;
            return Err(LedgerError::ScheduleAlreadyInitialized);
        }
        tx.execute_unprepared(SCHEMA).await?;
        tx.commit().await?;
        Ok(())
    }

    pub fn require_capture_source(&self, source: &CaptureSource) -> Result<()> {
        if source.database.is_empty()
            || source.database.len() > 63
            || source.database.chars().any(char::is_control)
            || source.identity.validate().is_err()
            || source.identity.system_identifier == self.pin.identity.system_identifier
        {
            return Err(LedgerError::Placement);
        }
        Ok(())
    }

    /// First start only, after the trusted adapter verifies the actual source
    /// and current writer fence. A retry must not start capture again.
    pub async fn start_scheduled_capture(
        &self,
        expected: &ScheduleClaim,
        source: &CaptureSource,
    ) -> Result<CaptureStart> {
        self.require_capture_source(source)?;
        let tx = self.db.begin().await?;
        let outcome: Result<CaptureStart> = async {
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SET LOCAL lock_timeout = '10s'; SET LOCAL statement_timeout = '15s'").await?;
        tx.execute_unprepared(LOCK).await?;
        let actual = claim(&tx, expected.claim_id)
            .await?
            .ok_or(LedgerError::Missing)?;
        if actual != *expected || actual.abandoned_by.is_some() {
            return Err(LedgerError::Conflict);
        }
        let inserted=tx.execute_raw(stmt("INSERT INTO backup_control.schedule_capture_starts(claim_id,source_database,source_system_identifier,source_database_oid) VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING",[expected.claim_id.into(),source.database.clone().into(),source.identity.system_identifier.clone().into(),i64::from(source.identity.database_oid).into()])).await?;
        if inserted.rows_affected() != 1 {
            return Err(LedgerError::Conflict);
        }
        Ok(CaptureStart {
            claim_id: expected.claim_id,
            source: source.clone(),
        })
        }.await;
        finish_tx(tx, outcome).await
    }

    /// Trusted capture adapter calls only after canonically verified durable
    /// vault readback. The immutable copy record alone does not prove capture.
    pub async fn finish_scheduled_capture(
        &self,
        start: &CaptureStart,
        expected: &ScheduleClaim,
        sha: &str,
        vault: &VaultPin,
    ) -> Result<ScheduledPublication> {
        self.require_capture_source(&start.source)?;
        if !valid_sha256(sha)
            || start.claim_id != expected.claim_id
            || expected.vault_id != vault.vault_id
        {
            return Err(LedgerError::Invalid);
        }
        // Verify the enrolled physical pin and recorded exact copy.
        self.archive_copy(sha, vault)
            .await?
            .ok_or(LedgerError::Prerequisite)?;
        let tx = self.db.begin().await?;
        let outcome: Result<ScheduledPublication> = async {
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SET LOCAL lock_timeout = '10s'; SET LOCAL statement_timeout = '15s'").await?;
        tx.execute_unprepared(LOCK).await?;
        let actual = claim(&tx, expected.claim_id)
            .await?
            .ok_or(LedgerError::Missing)?;
        if actual != *expected || actual.abandoned_by.is_some() {
            return Err(LedgerError::Conflict);
        }
        let row=tx.query_one_raw(stmt("SELECT source_database,source_system_identifier,source_database_oid FROM backup_control.schedule_capture_starts WHERE claim_id=$1",[start.claim_id.into()])).await?.ok_or(LedgerError::Prerequisite)?;
        if row.try_get::<String>("", "source_database")? != start.source.database
            || row.try_get::<String>("", "source_system_identifier")?
                != start.source.identity.system_identifier
            || row.try_get::<i64>("", "source_database_oid")?
                != i64::from(start.source.identity.database_oid)
        {
            return Err(LedgerError::Conflict);
        }
        if super::writer_drain::load_drain(&tx,start.claim_id).await?.is_some_and(|d|!d.resumed) {return Err(LedgerError::Conflict);}
        tx.execute_raw(stmt("INSERT INTO backup_control.schedule_publications(claim_id,archive_sha256,vault_id) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",[start.claim_id.into(),sha.to_owned().into(),vault.vault_id.into()])).await?;
        let receipt = load_publication(&tx, start.claim_id)
            .await?
            .ok_or(LedgerError::Missing)?;
        if receipt.archive_sha256 != sha || receipt.vault_id != vault.vault_id {
            return Err(LedgerError::Conflict);
        }
        Ok(receipt)
        }.await;
        finish_tx(tx, outcome).await
    }

    pub async fn scheduled_publication(&self, id: Uuid) -> Result<Option<ScheduledPublication>> {
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        let receipt = load_publication(&tx, id).await?;
        tx.commit().await?;
        Ok(receipt)
    }
}
