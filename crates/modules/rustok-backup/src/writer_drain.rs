//! Independent append-only deployment drain intents and checkpoints.
use super::schedule::{LOCK, claim, finish_tx};
use super::{
    ConnectionTrait, LedgerError, RecoveryLedger, Result, TransactionTrait, stmt, valid_sha256,
    verify_pin,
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
    fn validate(&self) -> Result<()> {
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
}

pub(super) async fn load_drain(
    tx: &impl ConnectionTrait,
    id: Uuid,
) -> Result<Option<WriterDrainStatus>> {
    tx.query_one_raw(stmt("SELECT plan_json,EXISTS(SELECT 1 FROM backup_control.capture_writer_drain_events e WHERE e.claim_id=d.claim_id AND e.phase=1) AS drained, EXISTS(SELECT 1 FROM backup_control.capture_writer_drain_events e WHERE e.claim_id=d.claim_id AND e.phase=2) AS resumed FROM backup_control.capture_writer_drains d WHERE claim_id=$1",[id.into()])).await?.map(|row| {
        let plan:WriterDrainPlan=serde_json::from_str(&row.try_get::<String>("","plan_json")?).map_err(|_|LedgerError::Invalid)?;
        plan.validate()?;
        Ok(WriterDrainStatus{plan,drained:row.try_get("","drained")?,resumed:row.try_get("","resumed")?})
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
            if old.plan!=*plan || (resumed && !old.drained) {return Err(LedgerError::Conflict);}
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
