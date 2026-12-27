//! Backup-owned immutable manual holds and read-only retention review.

use super::{
    AccessMode, ConnectionTrait, IsolationLevel, LedgerError, QueryResult, RecoveryLedger, Result,
    TransactionTrait, stmt, valid_sha256, verify_pin,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const SCHEMA: &str = r#"
CREATE TABLE backup_control.archive_holds (
  hold_id uuid PRIMARY KEY CHECK (hold_id <> '00000000-0000-0000-0000-000000000000'),
  archive_sha256 text COLLATE "C" NOT NULL REFERENCES backup_control.archives(archive_sha256),
  actor_id uuid NOT NULL CHECK (actor_id <> '00000000-0000-0000-0000-000000000000'),
  reason text NOT NULL CHECK (reason IN ('manual','investigation','recovery_drill')),
  created_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);
CREATE TABLE backup_control.archive_hold_releases (
  hold_id uuid PRIMARY KEY REFERENCES backup_control.archive_holds(hold_id),
  actor_id uuid NOT NULL CHECK (actor_id <> '00000000-0000-0000-0000-000000000000'),
  released_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);
CREATE TRIGGER immutable_backup_hold BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.archive_holds
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
CREATE TRIGGER immutable_backup_hold_release BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.archive_hold_releases
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
CREATE INDEX archive_hold_digest ON backup_control.archive_holds(archive_sha256,hold_id);
CREATE INDEX archive_registration_order ON backup_control.archives(registered_at DESC, archive_sha256 DESC);
CREATE INDEX recovery_archive_digest ON backup_control.operations(archive_sha256);
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldReason {
    Manual,
    Investigation,
    RecoveryDrill,
}

impl HoldReason {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "manual" => Ok(Self::Manual),
            "investigation" => Ok(Self::Investigation),
            "recovery_drill" => Ok(Self::RecoveryDrill),
            _ => Err(LedgerError::Invalid),
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Investigation => "investigation",
            Self::RecoveryDrill => "recovery_drill",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldRequest {
    pub hold_id: Uuid,
    pub archive_sha256: String,
    pub actor_id: Uuid,
    pub reason: HoldReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldRelease {
    pub actor_id: Uuid,
    pub released_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveHold {
    pub request: HoldRequest,
    pub created_at: String,
    pub release: Option<HoldRelease>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldPage {
    pub holds: Vec<ArchiveHold>,
    pub next_after: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionPolicy {
    /// Count only catalog entries with a historical managed-copy record.
    pub keep_latest: u16,
    /// Registration age, not source capture age.
    pub minimum_age_days: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionEntry {
    pub archive_sha256: String,
    pub registered_at: String,
    pub retained_by_count: bool,
    pub retained_by_age: bool,
    pub active_hold: bool,
    pub recovery_reference: bool,
    pub managed_copy_recorded: bool,
    /// Candidate for further operator review, never deletion permission.
    pub review_candidate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionReview {
    pub policy: RetentionPolicy,
    pub observed_at: String,
    pub entries: Vec<RetentionEntry>,
    pub next_after: Option<String>,
    pub deletion_authorized: bool,
}

const HOLD_SELECT: &str = "SELECT h.hold_id,h.archive_sha256,h.actor_id,h.reason,pg_catalog.to_char(h.created_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS created_at,r.actor_id AS release_actor,pg_catalog.to_char(r.released_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS released_at FROM backup_control.archive_holds h LEFT JOIN backup_control.archive_hold_releases r ON r.hold_id=h.hold_id";

fn hold_from_row(row: &QueryResult) -> Result<ArchiveHold> {
    let release_actor: Option<Uuid> = row.try_get("", "release_actor")?;
    let released_at: Option<String> = row.try_get("", "released_at")?;
    let release = match (release_actor, released_at) {
        (Some(actor_id), Some(released_at)) => Some(HoldRelease {
            actor_id,
            released_at,
        }),
        (None, None) => None,
        _ => return Err(LedgerError::Conflict),
    };
    Ok(ArchiveHold {
        request: HoldRequest {
            hold_id: row.try_get("", "hold_id")?,
            archive_sha256: row.try_get("", "archive_sha256")?,
            actor_id: row.try_get("", "actor_id")?,
            reason: HoldReason::parse(&row.try_get::<String>("", "reason")?)?,
        },
        created_at: row.try_get("", "created_at")?,
        release,
    })
}

async fn load_hold(tx: &impl ConnectionTrait, id: Uuid) -> Result<Option<ArchiveHold>> {
    tx.query_one_raw(stmt(
        &format!("{HOLD_SELECT} WHERE h.hold_id=$1"),
        [id.into()],
    ))
    .await?
    .map(|row| hold_from_row(&row))
    .transpose()
}

async fn lock_archive(tx: &impl ConnectionTrait, sha: &str) -> Result<()> {
    if !valid_sha256(sha) {
        return Err(LedgerError::Invalid);
    }
    tx.query_one_raw(stmt(
        "SELECT archive_sha256 FROM backup_control.archives WHERE archive_sha256=$1 FOR UPDATE",
        [sha.to_owned().into()],
    ))
    .await?
    .ok_or(LedgerError::Missing)?;
    Ok(())
}

impl RecoveryLedger {
    /// Explicit additive initialization, outside the restored application database.
    pub async fn initialize_retention(&self) -> Result<()> {
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
        let row = tx.query_one_raw(stmt("SELECT pg_catalog.to_regclass('backup_control.archive_holds') IS NOT NULL OR pg_catalog.to_regclass('backup_control.archive_hold_releases') IS NOT NULL AS occupied",[])).await?.ok_or(LedgerError::Placement)?;
        if row.try_get::<bool>("", "occupied")? {
            tx.rollback().await?;
            return Err(LedgerError::RetentionAlreadyInitialized);
        }
        tx.execute_unprepared(SCHEMA).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Caller must be a trusted current operator adapter. Actor attribution in
    /// this ledger is not authentication. Exact retry cannot re-activate a released hold.
    pub async fn hold(&self, request: &HoldRequest) -> Result<ArchiveHold> {
        if request.hold_id.is_nil() || request.actor_id.is_nil() {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        let result: Result<ArchiveHold> = async {
            verify_pin(&tx,&self.pin).await?;
            lock_archive(&tx,&request.archive_sha256).await?;
            tx.execute_raw(stmt("INSERT INTO backup_control.archive_holds(hold_id,archive_sha256,actor_id,reason) VALUES($1,$2,$3,$4) ON CONFLICT(hold_id) DO NOTHING", [
                request.hold_id.into(),request.archive_sha256.clone().into(),request.actor_id.into(),request.reason.as_str().to_owned().into(),
            ])).await?;
            let record = load_hold(&tx,request.hold_id).await?.ok_or(LedgerError::Missing)?;
            if record.request != *request { return Err(LedgerError::Conflict); }
            Ok(record)
        }.await;
        match result {
            Ok(record) => {
                tx.commit().await?;
                Ok(record)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    /// Release one exact hold, never another hold or a recovery reference.
    /// A separate immutable event retains both actor identities.
    pub async fn release_hold(
        &self,
        sha: &str,
        hold_id: Uuid,
        actor_id: Uuid,
    ) -> Result<ArchiveHold> {
        if hold_id.is_nil() || actor_id.is_nil() {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        let result: Result<ArchiveHold> = async {
            verify_pin(&tx, &self.pin).await?;
            lock_archive(&tx, sha).await?;
            let old = load_hold(&tx, hold_id).await?.ok_or(LedgerError::Missing)?;
            if old.request.archive_sha256 != sha {
                return Err(LedgerError::Conflict);
            }
            if let Some(release) = &old.release {
                if release.actor_id != actor_id {
                    return Err(LedgerError::Conflict);
                }
                return Ok(old);
            }
            tx.execute_raw(stmt(
                "INSERT INTO backup_control.archive_hold_releases(hold_id,actor_id) VALUES($1,$2)",
                [hold_id.into(), actor_id.into()],
            ))
            .await?;
            load_hold(&tx, hold_id).await?.ok_or(LedgerError::Missing)
        }
        .await;
        match result {
            Ok(record) => {
                tx.commit().await?;
                Ok(record)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    pub async fn hold_status(&self, hold_id: Uuid) -> Result<Option<ArchiveHold>> {
        if hold_id.is_nil() {
            return Err(LedgerError::Invalid);
        }
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        verify_pin(&tx, &self.pin).await?;
        let record = load_hold(&tx, hold_id).await?;
        tx.commit().await?;
        Ok(record)
    }

    /// Bounded per-archive history, including released holds.
    pub async fn archive_holds(
        &self,
        sha: &str,
        after: Option<Uuid>,
        limit: u16,
    ) -> Result<HoldPage> {
        if !valid_sha256(sha) || !(1..=100).contains(&limit) || after.is_some_and(|id| id.is_nil())
        {
            return Err(LedgerError::Invalid);
        }
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        verify_pin(&tx, &self.pin).await?;
        tx.query_one_raw(stmt(
            "SELECT 1 FROM backup_control.archives WHERE archive_sha256=$1",
            [sha.to_owned().into()],
        ))
        .await?
        .ok_or(LedgerError::Missing)?;
        let rows = tx.query_all_raw(stmt(&format!("{HOLD_SELECT} WHERE h.archive_sha256=$1 AND h.hold_id>$2 ORDER BY h.hold_id LIMIT $3"),[
            sha.to_owned().into(),after.unwrap_or(Uuid::nil()).into(),(i64::from(limit)+1).into()
        ])).await?;
        let mut holds = rows.iter().map(hold_from_row).collect::<Result<Vec<_>>>()?;
        let next_after = if holds.len() > usize::from(limit) {
            holds.truncate(usize::from(limit));
            Some(holds.last().ok_or(LedgerError::Invalid)?.request.hold_id)
        } else {
            None
        };
        tx.commit().await?;
        Ok(HoldPage { holds, next_after })
    }

    /// Bounded, repeatable-read diagnostic page. The database's transaction
    /// timestamp is authoritative for registration age. No destructive path
    /// may use this staleable preview as an authorization.
    pub async fn retention_review(
        &self,
        policy: &RetentionPolicy,
        after: Option<&str>,
        limit: u16,
    ) -> Result<RetentionReview> {
        if !(1..=1000).contains(&policy.keep_latest)
            || !(1..=3650).contains(&policy.minimum_age_days)
            || !(1..=100).contains(&limit)
            || after.is_some_and(|sha| !valid_sha256(sha))
        {
            return Err(LedgerError::Invalid);
        }
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        verify_pin(&tx, &self.pin).await?;
        let observed = tx.query_one_raw(stmt("SELECT pg_catalog.to_char(pg_catalog.transaction_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS observed_at",[])).await?.ok_or(LedgerError::Placement)?;
        let observed_at = observed.try_get("", "observed_at")?;
        let rows = tx.query_all_raw(stmt(r#"
WITH newest AS (
 SELECT a.archive_sha256 FROM backup_control.archives a
 WHERE EXISTS (SELECT 1 FROM backup_control.archive_copies c WHERE c.archive_sha256=a.archive_sha256)
 ORDER BY a.registered_at DESC,a.archive_sha256 DESC LIMIT $1
)
SELECT a.archive_sha256,
 pg_catalog.to_char(a.registered_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS registered_at,
 EXISTS(SELECT 1 FROM newest n WHERE n.archive_sha256=a.archive_sha256) AS retained_by_count,
 a.registered_at > pg_catalog.transaction_timestamp() - ($2::integer * INTERVAL '24 hours') AS retained_by_age,
 EXISTS(SELECT 1 FROM backup_control.archive_holds h
    WHERE h.archive_sha256=a.archive_sha256
      AND NOT EXISTS(SELECT 1 FROM backup_control.archive_hold_releases r WHERE r.hold_id=h.hold_id)) AS active_hold,
 EXISTS(SELECT 1 FROM backup_control.operations o WHERE o.archive_sha256=a.archive_sha256) AS recovery_reference,
 EXISTS(SELECT 1 FROM backup_control.archive_copies c WHERE c.archive_sha256=a.archive_sha256) AS managed_copy_recorded
FROM backup_control.archives a WHERE a.archive_sha256 > $3 ORDER BY a.archive_sha256 LIMIT $4
"#, [i64::from(policy.keep_latest).into(),i32::from(policy.minimum_age_days).into(),after.unwrap_or("").to_owned().into(),(i64::from(limit)+1).into()])).await?;
        let mut entries = rows
            .iter()
            .map(|r| {
                let retained_by_count: bool = r.try_get("", "retained_by_count")?;
                let retained_by_age: bool = r.try_get("", "retained_by_age")?;
                let active_hold: bool = r.try_get("", "active_hold")?;
                let recovery_reference: bool = r.try_get("", "recovery_reference")?;
                let managed_copy_recorded: bool = r.try_get("", "managed_copy_recorded")?;
                Ok::<_, LedgerError>(RetentionEntry {
                    archive_sha256: r.try_get("", "archive_sha256")?,
                    registered_at: r.try_get("", "registered_at")?,
                    retained_by_count,
                    retained_by_age,
                    active_hold,
                    recovery_reference,
                    managed_copy_recorded,
                    review_candidate: managed_copy_recorded
                        && !retained_by_count
                        && !retained_by_age
                        && !active_hold
                        && !recovery_reference,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let next_after = if entries.len() > usize::from(limit) {
            entries.truncate(usize::from(limit));
            Some(
                entries
                    .last()
                    .ok_or(LedgerError::Invalid)?
                    .archive_sha256
                    .clone(),
            )
        } else {
            None
        };
        tx.commit().await?;
        Ok(RetentionReview {
            policy: policy.clone(),
            observed_at,
            entries,
            next_after,
            deletion_authorized: false,
        })
    }
}
