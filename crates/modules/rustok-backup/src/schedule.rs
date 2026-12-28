//! Installation-wide schedule and durable firing claims, independent of restored data.

use super::{
    ConnectionTrait, DatabaseTransaction, LedgerError, QueryResult, RecoveryLedger, Result,
    TransactionTrait, stmt, verify_pin,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(super) const LOCK: &str =
    "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-schedule'),1)";
const SCHEMA: &str = r#"
CREATE TABLE backup_control.schedule_revisions (
  revision bigint PRIMARY KEY CHECK (revision > 0),
  request_id uuid UNIQUE NOT NULL,
  actor_id uuid NOT NULL,
  enabled boolean NOT NULL,
  first_due_epoch bigint NOT NULL CHECK (first_due_epoch BETWEEN 1 AND 253402300799),
  interval_hours integer NOT NULL CHECK (interval_hours BETWEEN 1 AND 168),
  vault_id uuid NOT NULL REFERENCES backup_control.vaults(vault_id),
  recorded_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
  UNIQUE(revision,vault_id)
);
CREATE TABLE backup_control.schedule_claims (
  claim_id uuid PRIMARY KEY,
  worker_id uuid NOT NULL,
  revision bigint NOT NULL,
  vault_id uuid NOT NULL,
  due_epoch bigint UNIQUE NOT NULL CHECK (due_epoch > 0),
  claimed_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
  FOREIGN KEY(revision,vault_id) REFERENCES backup_control.schedule_revisions(revision,vault_id)
);
CREATE TABLE backup_control.schedule_abandonments (
  claim_id uuid PRIMARY KEY REFERENCES backup_control.schedule_claims(claim_id),
  actor_id uuid NOT NULL,
  recorded_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);
CREATE TRIGGER immutable_schedule_revision BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.schedule_revisions
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
CREATE TRIGGER immutable_schedule_claim BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.schedule_claims
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
CREATE TRIGGER immutable_schedule_abandonment BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.schedule_abandonments
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduleChange {
    pub request_id: Uuid,
    pub actor_id: Uuid,
    pub expected_revision: i64,
    pub enabled: bool,
    /// First eligible instant, UNIX seconds (UTC).
    pub first_due_epoch: i64,
    pub interval_hours: i32,
    pub vault_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSchedule {
    pub revision: i64,
    pub change: ScheduleChange,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureClaim {
    pub claim_id: Uuid,
    pub worker_id: Uuid,
    pub vault_id: Uuid,
    #[serde(flatten)]
    pub origin: CaptureOrigin,
    pub abandoned_by: Option<Uuid>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "origin", rename_all = "snake_case")]
pub enum CaptureOrigin {
    Scheduled { revision: i64, due_epoch: i64 },
    Manual { request_id: Uuid },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ClaimOutcome {
    NotDue,
    Blocked { claim: CaptureClaim },
    Existing { claim: CaptureClaim },
    Acquired { claim: CaptureClaim },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleStatus {
    pub schedule: Option<BackupSchedule>,
    pub observed_epoch: i64,
    /// Latest eligible unclaimed firing, diagnostic until atomically claimed.
    pub due_epoch: Option<i64>,
    pub outstanding: Option<CaptureClaim>,
    /// No capture executor or automatic replay is admitted by this ledger.
    pub capture_authorized: bool,
}

fn schedule_from_row(row: QueryResult) -> Result<BackupSchedule> {
    let revision: i64 = row.try_get("", "revision")?;
    Ok(BackupSchedule {
        revision,
        change: ScheduleChange {
            request_id: row.try_get("", "request_id")?,
            actor_id: row.try_get("", "actor_id")?,
            expected_revision: revision - 1,
            enabled: row.try_get("", "enabled")?,
            first_due_epoch: row.try_get("", "first_due_epoch")?,
            interval_hours: row.try_get("", "interval_hours")?,
            vault_id: row.try_get("", "vault_id")?,
        },
    })
}

// The optional explicit manual-claim schema upgrade is not required for a
// schedule-only control store. The missing JSON field projects as NULL.
const CLAIM_SELECT: &str = "SELECT c.claim_id,c.worker_id,c.revision,c.vault_id,c.due_epoch,(to_jsonb(c)->>'manual_request_id')::uuid AS manual_request_id,a.actor_id AS abandoned_by FROM backup_control.schedule_claims c LEFT JOIN backup_control.schedule_abandonments a ON c.claim_id=a.claim_id";

fn claim_from_row(row: QueryResult) -> Result<CaptureClaim> {
    let origin = match (
        row.try_get::<Option<i64>>("", "revision")?,
        row.try_get::<Option<i64>>("", "due_epoch")?,
        row.try_get::<Option<Uuid>>("", "manual_request_id")?,
    ) {
        (Some(revision), Some(due_epoch), None) if revision > 0 && due_epoch > 0 => {
            CaptureOrigin::Scheduled {
                revision,
                due_epoch,
            }
        }
        (None, None, Some(request_id)) if !request_id.is_nil() => {
            CaptureOrigin::Manual { request_id }
        }
        _ => return Err(LedgerError::Placement),
    };
    Ok(CaptureClaim {
        claim_id: row.try_get("", "claim_id")?,
        worker_id: row.try_get("", "worker_id")?,
        vault_id: row.try_get("", "vault_id")?,
        origin,
        abandoned_by: row.try_get("", "abandoned_by")?,
    })
}

async fn current(tx: &impl ConnectionTrait) -> Result<Option<BackupSchedule>> {
    tx.query_one_raw(stmt(
        "SELECT * FROM backup_control.schedule_revisions ORDER BY revision DESC LIMIT 1",
        [],
    ))
    .await?
    .map(schedule_from_row)
    .transpose()
}

pub(super) async fn outstanding(tx: &impl ConnectionTrait) -> Result<Option<CaptureClaim>> {
    let rows = tx.query_all_raw(stmt(
        &format!("{CLAIM_SELECT} WHERE a.claim_id IS NULL AND NOT EXISTS (SELECT 1 FROM backup_control.schedule_publications p WHERE p.claim_id=c.claim_id) ORDER BY c.claim_id LIMIT 2"),
        [],
    )).await?;
    if rows.len() > 1 {
        return Err(LedgerError::Placement);
    }
    rows.into_iter().next().map(claim_from_row).transpose()
}

pub(super) async fn claim(tx: &impl ConnectionTrait, id: Uuid) -> Result<Option<CaptureClaim>> {
    tx.query_one_raw(stmt(
        &format!("{CLAIM_SELECT} WHERE c.claim_id=$1"),
        [id.into()],
    ))
    .await?
    .map(claim_from_row)
    .transpose()
}

pub(super) async fn now(tx: &impl ConnectionTrait) -> Result<i64> {
    Ok(tx
        .query_one_raw(stmt(
            "SELECT floor(extract(epoch FROM pg_catalog.clock_timestamp()))::bigint AS seconds",
            [],
        ))
        .await?
        .ok_or(LedgerError::Placement)?
        .try_get("", "seconds")?)
}

async fn latest_due(
    tx: &impl ConnectionTrait,
    schedule: &BackupSchedule,
    seconds: i64,
) -> Result<Option<i64>> {
    let first = schedule.change.first_due_epoch;
    if !schedule.change.enabled || seconds < first {
        return Ok(None);
    }
    let interval = i64::from(schedule.change.interval_hours) * 3600;
    let due = first + ((seconds - first) / interval) * interval;
    let last = tx
        .query_one_raw(stmt(
            "SELECT max(due_epoch) AS last_due FROM backup_control.schedule_claims",
            [],
        ))
        .await?
        .ok_or(LedgerError::Placement)?
        .try_get::<Option<i64>>("", "last_due")?;
    // A backward clock jump must never reclaim a previously passed slot.
    Ok((!last.is_some_and(|last| last >= due)).then_some(due))
}

pub(super) async fn read_schedule_status(tx: &impl ConnectionTrait) -> Result<ScheduleStatus> {
    let schedule = current(tx).await?;
    let observed_epoch = now(tx).await?;
    let outstanding = outstanding(tx).await?;
    let due_epoch = if outstanding.is_none() {
        if let Some(schedule) = &schedule {
            latest_due(tx, schedule, observed_epoch).await?
        } else {
            None
        }
    } else {
        None
    };
    let status = ScheduleStatus {
        schedule,
        observed_epoch,
        outstanding,
        due_epoch,
        capture_authorized: false,
    };
    Ok(status)
}

pub(super) async fn finish_tx<T>(tx: DatabaseTransaction, result: Result<T>) -> Result<T> {
    match result {
        Ok(value) => {
            tx.commit().await?;
            Ok(value)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}

impl RecoveryLedger {
    pub async fn initialize_schedule(&self) -> Result<()> {
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
        let row = tx.query_one_raw(stmt("SELECT pg_catalog.to_regclass('backup_control.schedule_revisions') IS NOT NULL OR pg_catalog.to_regclass('backup_control.schedule_claims') IS NOT NULL OR pg_catalog.to_regclass('backup_control.schedule_abandonments') IS NOT NULL AS occupied", [])).await?.ok_or(LedgerError::Placement)?;
        if row.try_get::<bool>("", "occupied")? {
            tx.rollback().await?;
            return Err(LedgerError::ScheduleAlreadyInitialized);
        }
        tx.execute_unprepared(SCHEMA).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Trusted operator adapter supplies current attribution. Exact request replay
    /// returns its original revision, never silently rewrites the current schedule.
    pub async fn change_schedule(&self, change: &ScheduleChange) -> Result<BackupSchedule> {
        if change.request_id.is_nil()
            || change.actor_id.is_nil()
            || change.vault_id.is_nil()
            || change.expected_revision < 0
            || !(1..=168).contains(&change.interval_hours)
            || !(1..=253402300799).contains(&change.first_due_epoch)
        {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        let outcome: Result<BackupSchedule> = async {
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SET LOCAL lock_timeout = '10s'; SET LOCAL statement_timeout = '15s'").await?;
        tx.execute_unprepared(LOCK).await?;
        if let Some(row) = tx
            .query_one_raw(stmt(
                "SELECT * FROM backup_control.schedule_revisions WHERE request_id=$1",
                [change.request_id.into()],
            ))
            .await?
        {
            let old = schedule_from_row(row)?;
            if old.change != *change {
                return Err(LedgerError::Conflict);
            }
            return Ok(old);
        }
        if current(&tx).await?.map_or(0, |s| s.revision) != change.expected_revision {
            return Err(LedgerError::Conflict);
        }
        // No retroactive firing on creating, editing or enabling a schedule.
        if change.enabled && change.first_due_epoch <= now(&tx).await? {
            return Err(LedgerError::Invalid);
        }
        if tx.query_one_raw(stmt(
            "SELECT 1 FROM backup_control.vaults WHERE vault_id=$1",
            [change.vault_id.into()],
        )).await?.is_none() {
            return Err(LedgerError::Invalid);
        }
        let revision = change
            .expected_revision
            .checked_add(1)
            .ok_or(LedgerError::Invalid)?;
        tx.execute_raw(stmt("INSERT INTO backup_control.schedule_revisions(revision,request_id,actor_id,enabled,first_due_epoch,interval_hours,vault_id) VALUES($1,$2,$3,$4,$5,$6,$7)", [
            revision.into(),change.request_id.into(),change.actor_id.into(),change.enabled.into(),change.first_due_epoch.into(),change.interval_hours.into(),change.vault_id.into()
        ])).await?;
        Ok(BackupSchedule {
            revision,
            change: change.clone(),
        })
        }.await;
        finish_tx(tx, outcome).await
    }

    pub async fn schedule_status(&self) -> Result<ScheduleStatus> {
        let tx = self.db.begin().await?;
        let outcome: Result<ScheduleStatus> = async {
            verify_pin(&tx, &self.pin).await?;
            tx.execute_unprepared(
                "SET LOCAL lock_timeout = '10s'; SET LOCAL statement_timeout = '15s'",
            )
            .await?;
            tx.execute_unprepared(LOCK).await?;
            read_schedule_status(&tx).await
        }
        .await;
        finish_tx(tx, outcome).await
    }

    /// Only one unresolved firing installation-wide, even across revisions.
    /// Latest due slot only; missed earlier slots are not replayed. A lost
    /// response returns Existing, never a second Acquired. No lease takeover.
    /// This is bookkeeping, not permission to initiate privileged archive IO.
    pub async fn claim_due(&self, id: Uuid, worker: Uuid, revision: i64) -> Result<ClaimOutcome> {
        if id.is_nil() || worker.is_nil() || revision <= 0 {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        let outcome: Result<ClaimOutcome> = async {
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SET LOCAL lock_timeout = '10s'; SET LOCAL statement_timeout = '15s'").await?;
        tx.execute_unprepared(LOCK).await?;
        let result = if let Some(old) = claim(&tx, id).await? {
            if old.worker_id != worker || !matches!(old.origin,CaptureOrigin::Scheduled {revision: actual,..} if actual == revision) {
                return Err(LedgerError::Conflict);
            }
            ClaimOutcome::Existing { claim: old }
        } else {
            let schedule = current(&tx).await?.ok_or(LedgerError::Missing)?;
            if schedule.revision != revision {
                return Err(LedgerError::Conflict);
            }
            if let Some(old) = outstanding(&tx).await? {
                ClaimOutcome::Blocked { claim: old }
            } else {
                let seconds=now(&tx).await?;
                if let Some(due)=latest_due(&tx,&schedule,seconds).await? {
                    tx.execute_raw(stmt("INSERT INTO backup_control.schedule_claims(claim_id,worker_id,revision,vault_id,due_epoch) VALUES($1,$2,$3,$4,$5)",[id.into(),worker.into(),revision.into(),schedule.change.vault_id.into(),due.into()])).await?;
                    ClaimOutcome::Acquired {claim:claim(&tx,id).await?.ok_or(LedgerError::Missing)?}
                } else {ClaimOutcome::NotDue}
            }
        };
        Ok(result)
        }.await;
        finish_tx(tx, outcome).await
    }

    /// Only after independently confirming no capture is running. Abandoning
    /// never rewinds the slot, deletes files, or retries an ambiguous attempt.
    pub async fn abandon_claim(&self, id: Uuid, actor: Uuid) -> Result<CaptureClaim> {
        if id.is_nil() || actor.is_nil() {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        let outcome: Result<CaptureClaim> = async {
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SET LOCAL lock_timeout = '10s'; SET LOCAL statement_timeout = '15s'").await?;
        tx.execute_unprepared(LOCK).await?;
        let old = claim(&tx, id).await?.ok_or(LedgerError::Missing)?;
        if super::writer_drain::load_drain(&tx,id).await?.is_some_and(|d|!d.resolved()) { return Err(LedgerError::Conflict); }
        if super::publication::load_publication(&tx, id)
            .await?
            .is_some()
        {
            return Err(LedgerError::Conflict);
        }
        if old.abandoned_by.is_some_and(|previous| previous != actor) {
            return Err(LedgerError::Conflict);
        }
        tx.execute_raw(stmt("INSERT INTO backup_control.schedule_abandonments(claim_id,actor_id) VALUES($1,$2) ON CONFLICT DO NOTHING",[id.into(),actor.into()])).await?;
        let result = claim(&tx, id).await?.ok_or(LedgerError::Missing)?;
        Ok(result)
        }.await;
        finish_tx(tx, outcome).await
    }
}
