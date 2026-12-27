//! Independent append-only deployment drain intents and checkpoints.
use super::schedule::{LOCK, claim, finish_tx};
use super::{
    ConnectionTrait, ControlDatabasePin, DatabaseTransaction, LedgerError, RecoveryLedger, Result,
    TransactionTrait, stmt, valid_sha256, verify_pin,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const SCHEMA: &str = r#"
CREATE TABLE backup_control.capture_writer_drains (
  claim_id uuid PRIMARY KEY REFERENCES backup_control.schedule_capture_starts(claim_id),
  plan_json text NOT NULL CHECK (octet_length(plan_json) BETWEEN 1 AND 65536)
);
CREATE TABLE backup_control.capture_writer_drain_events (
  claim_id uuid NOT NULL REFERENCES backup_control.capture_writer_drains(claim_id),
  phase smallint NOT NULL CHECK (phase BETWEEN 1 AND 2),
  preceding_phase smallint GENERATED ALWAYS AS (CASE WHEN phase=2 THEN 1::smallint ELSE NULL END) STORED,
  recorded_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp(),
  PRIMARY KEY(claim_id,phase),
  FOREIGN KEY(claim_id,preceding_phase) REFERENCES backup_control.capture_writer_drain_events(claim_id,phase)
);
CREATE TRIGGER immutable_capture_writer_drain BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.capture_writer_drains
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
CREATE TRIGGER immutable_capture_writer_drain_events BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.capture_writer_drain_events
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DockerWriter {
    pub id: String,
    pub status: String,
    pub started_at: String,
    pub finished_at: String,
    pub restart_count: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriterDrainPlan {
    pub claim_id: Uuid,
    pub daemon_id: String,
    pub installation_id: Uuid,
    pub stop_timeout_seconds: u32,
    pub writers: Vec<DockerWriter>,
}
impl WriterDrainPlan {
    pub(super) fn validate(&self) -> Result<()> {
        if self.claim_id.is_nil()
            || self.installation_id.is_nil()
            || self.daemon_id.is_empty()
            || self.daemon_id.len() > 128
            || self.daemon_id.chars().any(char::is_control)
            || !(5..=300).contains(&self.stop_timeout_seconds)
            || !(1..=32).contains(&self.writers.len())
            || !self.writers.windows(2).all(|w| w[0].id < w[1].id)
            || self.writers.iter().any(|w| {
                !valid_sha256(&w.id)
                    || !matches!(w.status.as_str(), "running" | "exited" | "created")
                    || w.started_at.len() > 64
                    || w.finished_at.len() > 64
                    || w.restart_count < 0
            })
        {
            return Err(LedgerError::Invalid);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriterDrainStatus {
    pub plan: WriterDrainPlan,
    pub drained: bool,
    pub resumed: bool,
    pub reconciliation: Option<WriterReconciliation>,
}
impl WriterDrainStatus {
    pub fn resolved(&self) -> bool {
        self.resumed
            || self
                .reconciliation
                .as_ref()
                .is_some_and(|r| r.observed.is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriterReconcileRequest {
    pub claim_id: Uuid,
    pub actor_id: Uuid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriterReconciliation {
    pub actor_id: Uuid,
    /// Observed original running/stopped state after explicit reconciliation.
    pub observed: Option<Vec<DockerWriter>>,
}

const RECONCILIATION_SCHEMA: &str = r#"
CREATE TABLE backup_control.writer_reconciliation_intents (
  claim_id uuid PRIMARY KEY REFERENCES backup_control.capture_writer_drains(claim_id),
  actor_id uuid NOT NULL,
  recorded_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);
CREATE TABLE backup_control.writer_reconciliation_completions (
  claim_id uuid PRIMARY KEY REFERENCES backup_control.writer_reconciliation_intents(claim_id),
  observed_json text NOT NULL CHECK (octet_length(observed_json) BETWEEN 1 AND 65536),
  recorded_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);
CREATE TRIGGER immutable_writer_reconciliation_intent BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.writer_reconciliation_intents
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
CREATE TRIGGER immutable_writer_reconciliation_completion BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.writer_reconciliation_completions
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
"#;

/// Dedicated transaction-scoped operation fence. A loss of session is not
/// evidence that the original worker stopped; independent operator confirmation
/// remains mandatory before initiating reconciliation.
pub struct WriterOperationGuard {
    tx: DatabaseTransaction,
    pin: ControlDatabasePin,
}
impl WriterOperationGuard {
    pub async fn verify(&self) -> Result<()> {
        verify_pin(&self.tx, &self.pin).await
    }
    pub async fn release(self) -> Result<()> {
        self.tx.rollback().await?;
        Ok(())
    }
}

pub(super) async fn load_drain(
    tx: &impl ConnectionTrait,
    id: Uuid,
) -> Result<Option<WriterDrainStatus>> {
    tx.query_one_raw(stmt("SELECT plan_json,EXISTS(SELECT 1 FROM backup_control.capture_writer_drain_events e WHERE e.claim_id=d.claim_id AND e.phase=1) AS drained, EXISTS(SELECT 1 FROM backup_control.capture_writer_drain_events e WHERE e.claim_id=d.claim_id AND e.phase=2) AS resumed,i.actor_id,c.observed_json FROM backup_control.capture_writer_drains d LEFT JOIN backup_control.writer_reconciliation_intents i ON i.claim_id=d.claim_id LEFT JOIN backup_control.writer_reconciliation_completions c ON c.claim_id=d.claim_id WHERE d.claim_id=$1",[id.into()])).await?.map(|row| {
        let plan:WriterDrainPlan=serde_json::from_str(&row.try_get::<String>("","plan_json")?).map_err(|_|LedgerError::Invalid)?;
        plan.validate()?;
        let actor:Option<Uuid>=row.try_get("","actor_id")?;
        let raw:Option<String>=row.try_get("","observed_json")?;
        let reconciliation=match (actor,raw) {
            (None,None)=>None,
            (Some(actor_id),raw)=>Some(WriterReconciliation{actor_id,observed:raw.map(|v|serde_json::from_str(&v).map_err(|_|LedgerError::Invalid)).transpose()?}),
            _=>return Err(LedgerError::Conflict),
        };
        Ok(WriterDrainStatus{plan,drained:row.try_get("","drained")?,resumed:row.try_get("","resumed")?,reconciliation})
    }).transpose()
}
impl RecoveryLedger {
    pub async fn initialize_writer_drain(&self) -> Result<()> {
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
        let row=tx.query_one_raw(stmt("SELECT pg_catalog.to_regclass('backup_control.capture_writer_drains') IS NOT NULL OR pg_catalog.to_regclass('backup_control.capture_writer_drain_events') IS NOT NULL AS occupied",[])).await?.ok_or(LedgerError::Placement)?;
        if row.try_get::<bool>("", "occupied")? {
            tx.rollback().await?;
            return Err(LedgerError::ScheduleAlreadyInitialized);
        }
        tx.execute_unprepared(SCHEMA).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Must succeed before any external stop. Exact retry never grants another stop.
    pub async fn record_writer_drain_plan(&self, plan: &WriterDrainPlan) -> Result<()> {
        plan.validate()?;
        let json = serde_json::to_string(plan).map_err(|_| LedgerError::Invalid)?;
        let tx = self.db.begin().await?;
        let result:Result<()>=async {
            verify_pin(&tx,&self.pin).await?;
            tx.execute_unprepared("SET LOCAL lock_timeout='10s'; SET LOCAL statement_timeout='15s'").await?;
            tx.execute_unprepared(LOCK).await?;
            let c=claim(&tx,plan.claim_id).await?.ok_or(LedgerError::Missing)?;
            if c.abandoned_by.is_some() || super::publication::load_publication(&tx,plan.claim_id).await?.is_some() {return Err(LedgerError::Conflict);}
            let inserted=tx.execute_raw(stmt("INSERT INTO backup_control.capture_writer_drains(claim_id,plan_json) VALUES($1,$2) ON CONFLICT DO NOTHING",[plan.claim_id.into(),json.into()])).await?;
            if inserted.rows_affected()!=1 {return Err(LedgerError::Conflict);}
            Ok(())
        }.await;
        finish_tx(tx, result).await
    }
    /// Trusted adapter records only after observed live supervisor state.
    pub async fn record_writer_drain_phase(
        &self,
        plan: &WriterDrainPlan,
        resumed: bool,
    ) -> Result<WriterDrainStatus> {
        plan.validate()?;
        let tx = self.db.begin().await?;
        let result:Result<WriterDrainStatus>=async {
            verify_pin(&tx,&self.pin).await?;
            tx.execute_unprepared("SET LOCAL lock_timeout='10s'; SET LOCAL statement_timeout='15s'").await?;
            tx.execute_unprepared(LOCK).await?;
            let old=load_drain(&tx,plan.claim_id).await?.ok_or(LedgerError::Missing)?;
            if old.plan!=*plan || old.reconciliation.is_some() || (resumed && !old.drained) {return Err(LedgerError::Conflict);}
            let phase:i16=if resumed {2}else{1};
            tx.execute_raw(stmt("INSERT INTO backup_control.capture_writer_drain_events(claim_id,phase) VALUES($1,$2) ON CONFLICT DO NOTHING",[plan.claim_id.into(),phase.into()])).await?;
            load_drain(&tx,plan.claim_id).await?.ok_or(LedgerError::Missing)
        }.await;
        finish_tx(tx, result).await
    }
    pub async fn writer_drain_status(&self, id: Uuid) -> Result<Option<WriterDrainStatus>> {
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        let result = load_drain(&tx, id).await;
        finish_tx(tx, result).await
    }
}

impl RecoveryLedger {
    pub async fn initialize_writer_reconciliation(&self) -> Result<()> {
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
        let row=tx.query_one_raw(stmt("SELECT pg_catalog.to_regclass('backup_control.writer_reconciliation_intents') IS NOT NULL OR pg_catalog.to_regclass('backup_control.writer_reconciliation_completions') IS NOT NULL AS occupied",[])).await?.ok_or(LedgerError::Placement)?;
        if row.try_get::<bool>("", "occupied")? {
            tx.rollback().await?;
            return Err(LedgerError::ScheduleAlreadyInitialized);
        }
        tx.execute_unprepared(RECONCILIATION_SCHEMA).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn acquire_writer_operation(&self, id: Uuid) -> Result<WriterOperationGuard> {
        if id.is_nil() {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        let result:Result<()> = async {
            verify_pin(&tx,&self.pin).await?;
            let row=tx.query_one_raw(stmt("SELECT pg_catalog.pg_try_advisory_xact_lock(pg_catalog.hashtextextended('rustok-backup-writer-operation:' || $1,0)) AS acquired",[id.to_string().into()])).await?.ok_or(LedgerError::Placement)?;
            if !row.try_get::<bool>("","acquired")? {return Err(LedgerError::Conflict);}
            Ok(())
        }.await;
        match result {
            Ok(()) => Ok(WriterOperationGuard {
                tx,
                pin: self.pin.clone(),
            }),
            Err(e) => {
                tx.rollback().await?;
                Err(e)
            }
        }
    }

    /// Called by the trusted recovery adapter owning the operation guard
    /// after the operator independently confirmed capture is no longer running.
    pub async fn begin_writer_reconciliation(
        &self,
        id: Uuid,
        actor: Uuid,
    ) -> Result<WriterDrainStatus> {
        if id.is_nil() || actor.is_nil() {
            return Err(LedgerError::Invalid);
        }
        let tx = self.db.begin().await?;
        let result:Result<WriterDrainStatus>=async {
            verify_pin(&tx,&self.pin).await?;
            tx.execute_unprepared("SET LOCAL lock_timeout='10s'; SET LOCAL statement_timeout='15s'").await?;
            tx.execute_unprepared(LOCK).await?;
            let old=load_drain(&tx,id).await?.ok_or(LedgerError::Missing)?;
            if let Some(reconciliation)=&old.reconciliation {
                if reconciliation.actor_id!=actor {return Err(LedgerError::Conflict);}
                return Ok(old);
            }
            let c=claim(&tx,id).await?.ok_or(LedgerError::Missing)?;
            if old.resumed || c.abandoned_by.is_some() || super::publication::load_publication(&tx,id).await?.is_some() {return Err(LedgerError::Conflict);}
            tx.execute_raw(stmt("INSERT INTO backup_control.writer_reconciliation_intents(claim_id,actor_id) VALUES($1,$2)",[id.into(),actor.into()])).await?;
            load_drain(&tx,id).await?.ok_or(LedgerError::Missing)
        }.await;
        finish_tx(tx, result).await
    }

    pub async fn finish_writer_reconciliation(
        &self,
        id: Uuid,
        actor: Uuid,
        observed: &[DockerWriter],
    ) -> Result<WriterDrainStatus> {
        let tx = self.db.begin().await?;
        let result:Result<WriterDrainStatus>=async {
            verify_pin(&tx,&self.pin).await?;
            tx.execute_unprepared("SET LOCAL lock_timeout='10s'; SET LOCAL statement_timeout='15s'").await?;
            tx.execute_unprepared(LOCK).await?;
            let old=load_drain(&tx,id).await?.ok_or(LedgerError::Missing)?;
            let reconciliation=old.reconciliation.as_ref().ok_or(LedgerError::Prerequisite)?;
            if reconciliation.actor_id!=actor || old.resumed {return Err(LedgerError::Conflict);}
            if let Some(previous)=&reconciliation.observed {
                if previous!=observed {return Err(LedgerError::Conflict);}
                return Ok(old);
            }
            if observed.len()!=old.plan.writers.len() || observed.iter().zip(&old.plan.writers).any(|(a,b)| a.id!=b.id || a.status!=b.status || a.started_at.len()>64 || a.finished_at.len()>64 || a.restart_count<0 || (b.status!="running" && a!=b)) {return Err(LedgerError::Conflict);}
            let evidence=serde_json::to_string(observed).map_err(|_|LedgerError::Invalid)?;
            tx.execute_raw(stmt("INSERT INTO backup_control.writer_reconciliation_completions(claim_id,observed_json) VALUES($1,$2)",[id.into(),evidence.into()])).await?;
            load_drain(&tx,id).await?.ok_or(LedgerError::Missing)
        }.await;
        finish_tx(tx, result).await
    }
}
