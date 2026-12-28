//! Immutable, short-lived create-now requests. The serving owner never
//! acquires execution authority from this queue. The standalone worker
//! consumes this state through the shared installation-wide capture lock.

use super::{
    AccessMode, ConnectionTrait, DatabaseTransaction, IsolationLevel, LedgerError, QueryResult,
    RecoveryLedger, Result, TransactionTrait, schedule, stmt, verify_pin,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const REQUEST_LIFETIME_SECONDS: i64 = 300;
const SCHEMA: &str = r#"
CREATE TABLE backup_control.manual_capture_requests (
  request_id uuid PRIMARY KEY,
  actor_id uuid NOT NULL,
  vault_id uuid NOT NULL REFERENCES backup_control.vaults(vault_id),
  accepted_epoch bigint NOT NULL CHECK (accepted_epoch BETWEEN 1 AND 253402300499),
  expires_epoch bigint NOT NULL CHECK (expires_epoch = accepted_epoch + 300),
  UNIQUE(request_id,vault_id),
  CHECK (request_id <> '00000000-0000-0000-0000-000000000000'::uuid),
  CHECK (actor_id <> '00000000-0000-0000-0000-000000000000'::uuid)
);
CREATE TABLE backup_control.manual_capture_resolutions (
  request_id uuid PRIMARY KEY REFERENCES backup_control.manual_capture_requests(request_id),
  kind text NOT NULL CHECK (kind IN ('cancelled','expired')),
  actor_id uuid,
  resolved_epoch bigint NOT NULL CHECK (resolved_epoch BETWEEN 1 AND 253402300799),
  CHECK ((kind='cancelled' AND actor_id IS NOT NULL AND actor_id <> '00000000-0000-0000-0000-000000000000'::uuid)
         OR (kind='expired' AND actor_id IS NULL))
);
CREATE INDEX manual_capture_requests_expiry ON backup_control.manual_capture_requests(expires_epoch,request_id);
CREATE TRIGGER immutable_manual_capture_request BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.manual_capture_requests
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
CREATE TRIGGER immutable_manual_capture_resolution BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.manual_capture_resolutions
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManualCaptureIntent {
    pub request_id: Uuid,
    /// Supplied only by a trusted operator adapter, not public input.
    pub actor_id: Uuid,
    pub vault_id: Uuid,
}

pub use rustok_backup_ports::ManualCaptureState;

/// Request identity and current diagnostic status, never an executable
/// capture permit. The request lifetime is fixed by the owner database clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualCaptureRequest {
    pub intent: ManualCaptureIntent,
    pub accepted_epoch: i64,
    pub expires_epoch: i64,
    pub state: ManualCaptureState,
    pub resolved_epoch: Option<i64>,
    pub cancelled_by: Option<Uuid>,
    pub claim_id: Option<Uuid>,
    pub claimed_epoch: Option<i64>,
    pub archive_sha256: Option<String>,
    pub capture_authorized: bool,
}

const SELECT_CLAIMED: &str = "SELECT r.request_id,r.actor_id,r.vault_id,r.accepted_epoch,r.expires_epoch,x.kind,x.actor_id AS cancelled_by,x.resolved_epoch,c.claim_id,floor(extract(epoch FROM c.claimed_at))::bigint AS claimed_epoch,a.actor_id AS abandoned_by,p.archive_sha256 FROM backup_control.manual_capture_requests r LEFT JOIN backup_control.manual_capture_resolutions x USING(request_id) LEFT JOIN backup_control.schedule_claims c ON c.manual_request_id=r.request_id LEFT JOIN backup_control.schedule_abandonments a ON a.claim_id=c.claim_id LEFT JOIN backup_control.schedule_publications p ON p.claim_id=c.claim_id";
const SELECT_UNCLAIMED_SCHEMA: &str = "SELECT r.request_id,r.actor_id,r.vault_id,r.accepted_epoch,r.expires_epoch,x.kind,x.actor_id AS cancelled_by,x.resolved_epoch,NULL::uuid AS claim_id,NULL::bigint AS claimed_epoch,NULL::uuid AS abandoned_by,NULL::text AS archive_sha256 FROM backup_control.manual_capture_requests r LEFT JOIN backup_control.manual_capture_resolutions x USING(request_id)";

fn request_from_row(row: QueryResult, observed_epoch: i64) -> Result<ManualCaptureRequest> {
    let accepted_epoch: i64 = row.try_get("", "accepted_epoch")?;
    let expires_epoch: i64 = row.try_get("", "expires_epoch")?;
    let resolved_epoch: Option<i64> = row.try_get("", "resolved_epoch")?;
    let cancelled_by: Option<Uuid> = row.try_get("", "cancelled_by")?;
    let kind: Option<String> = row.try_get("", "kind")?;
    let claim_id: Option<Uuid> = row.try_get("", "claim_id")?;
    let claimed_epoch: Option<i64> = row.try_get("", "claimed_epoch")?;
    let abandoned_by: Option<Uuid> = row.try_get("", "abandoned_by")?;
    let archive_sha256: Option<String> = row.try_get("", "archive_sha256")?;
    let state = if claim_id.is_some() {
        if kind.is_some()
            || cancelled_by.is_some()
            || resolved_epoch.is_some()
            || !claimed_epoch.is_some_and(|epoch| (accepted_epoch..expires_epoch).contains(&epoch))
            || (abandoned_by.is_some() && archive_sha256.is_some())
        {
            return Err(LedgerError::Placement);
        }
        if let Some(digest) = &archive_sha256 {
            if !crate::valid_sha256(digest) {
                return Err(LedgerError::Placement);
            }
            ManualCaptureState::Published
        } else if abandoned_by.is_some() {
            ManualCaptureState::Abandoned
        } else {
            ManualCaptureState::Claimed
        }
    } else {
        if claimed_epoch.is_some() || abandoned_by.is_some() || archive_sha256.is_some() {
            return Err(LedgerError::Placement);
        }
        match kind.as_deref() {
            Some("cancelled")
                if cancelled_by.is_some()
                    && resolved_epoch
                        .is_some_and(|time| (accepted_epoch..expires_epoch).contains(&time)) =>
            {
                ManualCaptureState::Cancelled
            }
            Some("expired")
                if cancelled_by.is_none()
                    && resolved_epoch.is_some_and(|time| time >= expires_epoch) =>
            {
                ManualCaptureState::Expired
            }
            None if cancelled_by.is_none()
                && resolved_epoch.is_none()
                && observed_epoch >= accepted_epoch =>
            {
                if observed_epoch >= expires_epoch {
                    ManualCaptureState::Expired
                } else {
                    ManualCaptureState::Pending
                }
            }
            _ => return Err(LedgerError::Placement),
        }
    };
    Ok(ManualCaptureRequest {
        intent: ManualCaptureIntent {
            request_id: row.try_get("", "request_id")?,
            actor_id: row.try_get("", "actor_id")?,
            vault_id: row.try_get("", "vault_id")?,
        },
        accepted_epoch,
        expires_epoch,
        state,
        resolved_epoch,
        cancelled_by,
        claim_id,
        claimed_epoch,
        archive_sha256,
        capture_authorized: false,
    })
}

async fn by_id(
    tx: &impl ConnectionTrait,
    id: Uuid,
    observed_epoch: i64,
) -> Result<Option<ManualCaptureRequest>> {
    let select = if manual_claim_schema_present(tx).await? {
        SELECT_CLAIMED
    } else {
        SELECT_UNCLAIMED_SCHEMA
    };
    tx.query_one_raw(stmt(
        &format!("{select} WHERE r.request_id=$1"),
        [id.into()],
    ))
    .await?
    .map(|row| request_from_row(row, observed_epoch))
    .transpose()
}

async fn unresolved(
    tx: &impl ConnectionTrait,
    observed_epoch: i64,
) -> Result<Option<ManualCaptureRequest>> {
    let (select, unclaimed) = if manual_claim_schema_present(tx).await? {
        (SELECT_CLAIMED, " AND c.claim_id IS NULL")
    } else {
        (SELECT_UNCLAIMED_SCHEMA, "")
    };
    let rows = tx
        .query_all_raw(stmt(
            &format!(
                "{select} WHERE x.request_id IS NULL{unclaimed} ORDER BY r.accepted_epoch,r.request_id LIMIT 2"
            ),
            [],
        ))
        .await?;
    if rows.len() > 1 {
        return Err(LedgerError::Placement);
    }
    rows.into_iter()
        .next()
        .map(|row| request_from_row(row, observed_epoch))
        .transpose()
}

/// Called only while holding the shared capture/schedule advisory lock.
/// Record expiry once using the database clock; an observed expired intent
/// cannot be revived by a later backwards clock adjustment.
async fn settle_expiry(
    tx: &impl ConnectionTrait,
    observed_epoch: i64,
) -> Result<Option<ManualCaptureRequest>> {
    let Some(request) = unresolved(tx, observed_epoch).await? else {
        return Ok(None);
    };
    if request.state == ManualCaptureState::Expired {
        tx.execute_raw(stmt("INSERT INTO backup_control.manual_capture_resolutions(request_id,kind,actor_id,resolved_epoch) VALUES($1,'expired',NULL,$2)",
            [request.intent.request_id.into(),observed_epoch.into()])).await?;
        return Ok(None);
    }
    Ok(Some(request))
}

async fn lock(tx: &DatabaseTransaction, ledger: &RecoveryLedger) -> Result<i64> {
    verify_pin(tx, &ledger.pin).await?;
    tx.execute_unprepared("SET LOCAL lock_timeout = '10s'; SET LOCAL statement_timeout = '15s'")
        .await?;
    tx.execute_unprepared(schedule::LOCK).await?;
    schedule::now(tx).await
}

const MANUAL_CLAIM_SCHEMA: &str = r#"
ALTER TABLE backup_control.schedule_claims
  ALTER COLUMN revision DROP NOT NULL,
  ALTER COLUMN due_epoch DROP NOT NULL,
  ADD COLUMN manual_request_id uuid UNIQUE,
  ADD FOREIGN KEY(manual_request_id,vault_id) REFERENCES backup_control.manual_capture_requests(request_id,vault_id),
  ADD CONSTRAINT capture_claim_origin CHECK (
     (manual_request_id IS NULL AND revision IS NOT NULL AND due_epoch IS NOT NULL)
     OR (manual_request_id IS NOT NULL AND revision IS NULL AND due_epoch IS NULL)
  );
"#;

pub(crate) async fn manual_claim_schema_present(tx: &impl ConnectionTrait) -> Result<bool> {
    let row = tx.query_one_raw(stmt("SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_attribute WHERE attrelid=pg_catalog.to_regclass('backup_control.schedule_claims') AND attname='manual_request_id' AND NOT attisdropped) AS present",[])).await?.ok_or(LedgerError::Placement)?;
    Ok(row.try_get("", "present")?)
}

impl RecoveryLedger {
    /// Upgrade the shared claim table in the independent control database.
    /// Scheduled rows retain their revision/due slot. A manual row must bind
    /// a real request and has neither a revision nor a due slot.
    pub async fn initialize_manual_claims(&self) -> Result<()> {
        let tx = self.db.begin().await?;
        let result: Result<()> = async {
            lock(&tx,self).await?;
            tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
            if manual_claim_schema_present(&tx).await? {return Err(LedgerError::ManualClaimsAlreadyInitialized);}
            if schedule::outstanding(&tx).await?.is_some() {return Err(LedgerError::Conflict);}
            tx.execute_unprepared(MANUAL_CLAIM_SCHEMA).await?;
            Ok(())
        }.await;
        schedule::finish_tx(tx, result).await
    }

    /// A schedule-only deployment remains operational without the optional
    /// manual schema. The standalone worker checks the explicit upgrade.
    pub async fn manual_claims_enabled(&self) -> Result<bool> {
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let result = async {
            verify_pin(&tx, &self.pin).await?;
            manual_claim_schema_present(&tx).await
        }
        .await;
        schedule::finish_tx(tx, result).await
    }

    /// Under the same schedule claim lock, bind one unexpired pending intent
    /// to this exact worker attempt. Replay of the same acquired claim is
    /// Existing, not a second execution. A scheduled or manual outstanding
    /// capture prevents acquisition irrespective of which origin requested it.
    pub async fn claim_manual_capture(
        &self,
        claim_id: Uuid,
        worker_id: Uuid,
        request_id: Uuid,
        vault_id: Uuid,
    ) -> Result<crate::ClaimOutcome> {
        use crate::{CaptureOrigin, ClaimOutcome};
        if [claim_id, worker_id, request_id, vault_id]
            .into_iter()
            .any(|id| id.is_nil())
        {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        let result: Result<ClaimOutcome> = async {
            let now = lock(&tx,self).await?;
            if !manual_claim_schema_present(&tx).await? {return Err(LedgerError::Prerequisite);}
            if let Some(existing) = schedule::claim(&tx,claim_id).await? {
                if existing.worker_id != worker_id || existing.vault_id != vault_id || existing.origin != (CaptureOrigin::Manual {request_id}) {
                    return Err(LedgerError::Conflict);
                }
                return Ok(ClaimOutcome::Existing {claim:existing});
            }
            let pending = settle_expiry(&tx,now).await?;
            let request = by_id(&tx,request_id,now).await?.ok_or(LedgerError::Missing)?;
            if request.intent.vault_id != vault_id {return Err(LedgerError::Conflict);}
            match request.state {
                ManualCaptureState::Cancelled | ManualCaptureState::Expired => return Ok(ClaimOutcome::NotDue),
                ManualCaptureState::Claimed | ManualCaptureState::Published | ManualCaptureState::Abandoned => return Err(LedgerError::Conflict),
                ManualCaptureState::Pending => {}
            }
            if pending.as_ref().map(|r| r.intent.request_id) != Some(request_id) {return Err(LedgerError::Conflict);}
            if let Some(claim) = schedule::outstanding(&tx).await? {return Ok(ClaimOutcome::Blocked {claim});}
            // Record the actual clock observation used for admission; no
            // fabricated schedule due instant or revision is needed.
            tx.execute_raw(stmt("INSERT INTO backup_control.schedule_claims(claim_id,worker_id,vault_id,manual_request_id,claimed_at) VALUES($1,$2,$3,$4,pg_catalog.to_timestamp($5::double precision))",
                [claim_id.into(),worker_id.into(),vault_id.into(),request_id.into(),now.into()])).await?;
            Ok(ClaimOutcome::Acquired {claim:schedule::claim(&tx,claim_id).await?.ok_or(LedgerError::Missing)?})
        }.await;
        schedule::finish_tx(tx, result).await
    }

    /// Explicit, additive independent schema provision. Does not enable a
    /// worker or change any schedule, application schema, or archive.
    pub async fn initialize_manual_requests(&self) -> Result<()> {
        let tx = self.db.begin().await?;
        let result: Result<()> = async {
            lock(&tx,self).await?;
            tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
            let row = tx.query_one_raw(stmt("SELECT pg_catalog.to_regclass('backup_control.manual_capture_requests') IS NOT NULL OR pg_catalog.to_regclass('backup_control.manual_capture_resolutions') IS NOT NULL AS occupied, pg_catalog.to_regclass('backup_control.schedule_claims') IS NOT NULL AS schedule_present",[])).await?.ok_or(LedgerError::Placement)?;
            if row.try_get::<bool>("","occupied")? {return Err(LedgerError::ManualRequestsAlreadyInitialized);}
            if !row.try_get::<bool>("","schedule_present")? {return Err(LedgerError::Prerequisite);}
            tx.execute_unprepared(SCHEMA).await?;
            Ok(())
        }.await;
        schedule::finish_tx(tx, result).await
    }

    /// Receive an authenticated, explicitly requested manual intent. Exact
    /// replay preserves original time and immutable payload, never extends
    /// the five-minute lifetime. Only one unexpired request can await a claim;
    /// a different request cannot silently replace it.
    pub async fn request_manual_capture(
        &self,
        intent: &ManualCaptureIntent,
    ) -> Result<ManualCaptureRequest> {
        self.admit_manual_capture(intent, false).await
    }

    /// The connected operator must use an installed manual execution schema.
    /// Internal offline intent preparation may precede schema admission.
    #[cfg(feature = "operator-control")]
    pub(crate) async fn request_manual_capture_for_operator(
        &self,
        intent: &ManualCaptureIntent,
    ) -> Result<ManualCaptureRequest> {
        self.admit_manual_capture(intent, true).await
    }

    async fn admit_manual_capture(
        &self,
        intent: &ManualCaptureIntent,
        require_execution_schema: bool,
    ) -> Result<ManualCaptureRequest> {
        if intent.request_id.is_nil() || intent.actor_id.is_nil() || intent.vault_id.is_nil() {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        let result: Result<ManualCaptureRequest> = async {
            let now = lock(&tx,self).await?;
            if require_execution_schema {
                crate::catalog::require_passport_schema(&tx).await?;
                if !manual_claim_schema_present(&tx).await? {
                    return Err(LedgerError::Prerequisite);
                }
            }
            let pending = settle_expiry(&tx,now).await?;
            if let Some(existing) = by_id(&tx,intent.request_id,now).await? {
                if existing.intent != *intent {return Err(LedgerError::Conflict);}
                return Ok(existing);
            }
            if pending.is_some() {return Err(LedgerError::Conflict);}
            if tx.query_one_raw(stmt("SELECT 1 FROM backup_control.vaults WHERE vault_id=$1",[intent.vault_id.into()])).await?.is_none() {
                return Err(LedgerError::Invalid);
            }
            let expires = now.checked_add(REQUEST_LIFETIME_SECONDS).filter(|expiry| *expiry <= 253402300799 && now > 0).ok_or(LedgerError::Placement)?;
            tx.execute_raw(stmt("INSERT INTO backup_control.manual_capture_requests(request_id,actor_id,vault_id,accepted_epoch,expires_epoch) VALUES($1,$2,$3,$4,$5)",
                [intent.request_id.into(),intent.actor_id.into(),intent.vault_id.into(),now.into(),expires.into()])).await?;
            by_id(&tx,intent.request_id,now).await?.ok_or(LedgerError::Missing)
        }.await;
        schedule::finish_tx(tx, result).await
    }

    /// Exact read-only diagnostic. A deadline observed as passed here is not
    /// execution authority; the claim path must settle/recheck under the lock.
    pub async fn manual_capture_status(&self, id: Uuid) -> Result<Option<ManualCaptureRequest>> {
        if id.is_nil() {
            return Err(LedgerError::Invalid);
        }
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let result = async {
            verify_pin(&tx, &self.pin).await?;
            tx.execute_unprepared(
                "SET LOCAL lock_timeout = '2s'; SET LOCAL statement_timeout = '3s'",
            )
            .await?;
            let now = schedule::now(&tx).await?;
            by_id(&tx, id, now).await
        }
        .await;
        schedule::finish_tx(tx, result).await
    }

    /// Reconcile expired unclaimed intent, then observe the sole pending
    /// request. This is not a claim and can never start privileged effects.
    pub async fn pending_manual_capture(&self) -> Result<Option<ManualCaptureRequest>> {
        let tx = self.db.begin().await?;
        let result = async {
            let now = lock(&tx, self).await?;
            settle_expiry(&tx, now).await
        }
        .await;
        schedule::finish_tx(tx, result).await
    }

    /// Only the unclaimed request is cancellable; no writer is interrupted.
    /// A second cancellation by the same operator is idempotent.
    pub async fn cancel_manual_capture(
        &self,
        id: Uuid,
        actor: Uuid,
    ) -> Result<ManualCaptureRequest> {
        if id.is_nil() || actor.is_nil() {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        let result: Result<ManualCaptureRequest> = async {
            let now = lock(&tx,self).await?;
            let pending = settle_expiry(&tx,now).await?;
            let existing = by_id(&tx,id,now).await?.ok_or(LedgerError::Missing)?;
            if existing.state == ManualCaptureState::Cancelled && existing.cancelled_by == Some(actor) {
                return Ok(existing);
            }
            if pending.as_ref().map(|request| request.intent.request_id) != Some(id) {
                return Err(LedgerError::Conflict);
            }
            tx.execute_raw(stmt("INSERT INTO backup_control.manual_capture_resolutions(request_id,kind,actor_id,resolved_epoch) VALUES($1,'cancelled',$2,$3)",
                [id.into(),actor.into(),now.into()])).await?;
            by_id(&tx,id,now).await?.ok_or(LedgerError::Missing)
        }.await;
        schedule::finish_tx(tx, result).await
    }
}
