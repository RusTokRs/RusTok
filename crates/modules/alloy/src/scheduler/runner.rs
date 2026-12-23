use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;

use chrono::{Duration as ChronoDuration, Utc};
use cron::Schedule;
use rustok_runtime::{ModuleWorkError, ModuleWorkPoller, ModuleWorkScheduler};
use std::time::Duration;
use tokio::sync::{RwLock, watch};
use tracing::{error, info, warn};

use crate::context::{ExecutionContext, ExecutionPhase};
use crate::model::{Script, ScriptId, ScriptTrigger};
use crate::runner::ScriptExecutor;
use crate::storage::{ScriptQuery, ScriptRegistry};

use super::job::ScheduledJob;

const EVIDENCE_RETENTION_SWEEP_LIMIT: u16 = 64;
const EVIDENCE_RETENTION_SWEEP_INTERVAL: ChronoDuration = ChronoDuration::minutes(1);

pub struct Scheduler<S: ScriptRegistry + 'static> {
    executor: Arc<ScriptExecutor<S>>,
    registry: Arc<S>,
    jobs: Arc<RwLock<HashMap<ScriptId, ScheduledJob>>>,
    stop_signal: Arc<parking_lot::Mutex<Option<watch::Sender<bool>>>>,
    retention_next_run: Arc<RwLock<chrono::DateTime<Utc>>>,
}

impl<S: ScriptRegistry + 'static> Clone for Scheduler<S> {
    fn clone(&self) -> Self {
        Self {
            executor: self.executor.clone(),
            registry: self.registry.clone(),
            jobs: self.jobs.clone(),
            stop_signal: self.stop_signal.clone(),
            retention_next_run: self.retention_next_run.clone(),
        }
    }
}

struct RunningGuard(Arc<parking_lot::Mutex<Option<watch::Sender<bool>>>>);
impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.0.lock().take();
    }
}

#[async_trait::async_trait]
impl<S: ScriptRegistry + 'static> ModuleWorkPoller for Scheduler<S> {
    fn worker_slug(&self) -> &'static str {
        "alloy_embedded_cron"
    }

    async fn poll(&self, stop: &watch::Receiver<bool>) -> Result<(), ModuleWorkError> {
        self.tick_with_stop(stop).await;
        Ok(())
    }

    async fn drain(&self) {}
}

impl<S: ScriptRegistry + 'static> Scheduler<S> {
    pub fn new(executor: ScriptExecutor<S>, registry: Arc<S>) -> Self {
        Self {
            executor: Arc::new(executor),
            registry,
            jobs: Arc::new(RwLock::new(HashMap::new())),
            stop_signal: Arc::new(parking_lot::Mutex::new(None)),
            retention_next_run: Arc::new(RwLock::new(Utc::now())),
        }
    }

    pub async fn load_jobs(&self) -> Result<usize, crate::error::ScriptError> {
        let scripts = self.registry.find(ScriptQuery::Scheduled).await?;
        let mut jobs = self.jobs.write().await;
        jobs.clear();

        for script in scripts {
            if let ScriptTrigger::Cron { expression } = &script.trigger {
                match self.create_job(&script, expression) {
                    Ok(job) => {
                        info!("Loaded cron job: {} ({})", script.name, expression);
                        jobs.insert(script.id, job);
                    }
                    Err(err) => {
                        warn!("Invalid cron expression for {}: {}", script.name, err);
                    }
                }
            }
        }

        Ok(jobs.len())
    }

    /// Standalone in-memory compatibility entry point. Production uses the
    /// Alloy-owned durable poller instead, through module-work registration.
    pub async fn start(&self) {
        let (sender, receiver) = watch::channel(false);
        let _running = {
            let mut stop = self.stop_signal.lock();
            if stop.is_some() {
                warn!("Scheduler already running");
                return;
            }
            *stop = Some(sender);
            RunningGuard(self.stop_signal.clone())
        };
        let scheduler = ModuleWorkScheduler::new();
        if let Err(error) = scheduler.register_poller(Arc::new(self.clone())).await {
            error!(%error, "Alloy embedded scheduler registration failed");
            return;
        }
        scheduler
            .run_until_stopped(receiver, Duration::from_secs(1))
            .await;
    }

    pub async fn stop(&self) {
        if let Some(stop) = self.stop_signal.lock().as_ref() {
            stop.send_replace(true);
        }
    }

    pub async fn status(&self) -> Vec<ScheduledJob> {
        let jobs = self.jobs.read().await;
        jobs.values().cloned().collect()
    }

    #[cfg(test)]
    async fn tick(&self) {
        let (_keepalive, stop) = watch::channel(false);
        self.tick_with_stop(&stop).await;
    }

    async fn tick_with_stop(&self, stop: &watch::Receiver<bool>) {
        if *stop.borrow() {
            return;
        }
        let now = Utc::now();
        self.reap_expired_evidence(now).await;
        let mut jobs_to_run = Vec::new();

        {
            let jobs = self.jobs.read().await;
            for (id, job) in jobs.iter() {
                if !job.running && job.next_run <= now {
                    jobs_to_run.push(*id);
                }
            }
        }

        for script_id in jobs_to_run {
            if *stop.borrow() {
                break;
            }
            self.execute_job(script_id).await;
        }
    }

    async fn reap_expired_evidence(&self, now: chrono::DateTime<Utc>) {
        {
            let mut next_run = self.retention_next_run.write().await;
            if *next_run > now {
                return;
            }
            *next_run = now + EVIDENCE_RETENTION_SWEEP_INTERVAL;
        }

        match self
            .registry
            .purge_expired_evidence(now, EVIDENCE_RETENTION_SWEEP_LIMIT)
            .await
        {
            Ok(0) => {}
            Ok(purged) => info!(purged, "Purged expired Alloy draft evidence"),
            Err(error) => error!(error = %error, "Alloy evidence retention sweep failed"),
        }
    }

    async fn execute_job(&self, script_id: ScriptId) {
        {
            let mut jobs = self.jobs.write().await;
            if let Some(job) = jobs.get_mut(&script_id) {
                job.running = true;
            }
        }

        let script = match self.registry.get(script_id).await {
            Ok(script) => script,
            Err(err) => {
                error!("Failed to load scheduled script {}: {}", script_id, err);
                self.mark_finished(script_id).await;
                return;
            }
        };

        let still_scheduled = {
            let jobs = self.jobs.read().await;
            jobs.get(&script_id).is_some_and(|job| script.is_executable()
                && matches!(&script.trigger, ScriptTrigger::Cron { expression } if expression == &job.cron_expression))
        };
        if !still_scheduled {
            self.jobs.write().await.remove(&script_id);
            return;
        }

        info!("Executing scheduled script: {}", script.name);

        let ctx = ExecutionContext::new(ExecutionPhase::Scheduled)
            .with_tenant(script.tenant_id.to_string());
        let result = self.executor.execute(&script, &ctx, None).await;

        self.update_schedule(&script).await;

        match result.outcome {
            crate::runner::ExecutionOutcome::Failed { error } => {
                error!("Scheduled script {} failed: {}", script.name, error);
            }
            crate::runner::ExecutionOutcome::Aborted { reason } => {
                warn!("Scheduled script {} aborted: {}", script.name, reason);
            }
            crate::runner::ExecutionOutcome::Success { .. } => {
                info!(
                    "Scheduled script {} completed in {}ms",
                    script.name,
                    result.duration_ms()
                );
            }
        }
    }

    async fn mark_finished(&self, script_id: ScriptId) {
        let mut jobs = self.jobs.write().await;
        if let Some(job) = jobs.get_mut(&script_id) {
            job.running = false;
        }
    }

    async fn update_schedule(&self, script: &Script) {
        let mut jobs = self.jobs.write().await;
        if let Some(job) = jobs.get_mut(&script.id) {
            job.running = false;
            job.last_run = Some(Utc::now());

            if let Some(next) = Schedule::from_str(&job.cron_expression)
                .ok()
                .and_then(|schedule| schedule.upcoming(Utc).next())
            {
                job.next_run = next;
            }
        }
    }

    fn create_job(
        &self,
        script: &Script,
        cron_expr: &str,
    ) -> Result<ScheduledJob, crate::error::ScriptError> {
        let schedule = Schedule::from_str(cron_expr).map_err(|err| {
            crate::error::ScriptError::InvalidTrigger(format!("Invalid cron: {err}"))
        })?;

        let next_run = schedule.upcoming(Utc).next().ok_or_else(|| {
            crate::error::ScriptError::InvalidTrigger("No upcoming schedule".to_string())
        })?;

        Ok(ScheduledJob {
            script_id: script.id,
            script_name: script.name.clone(),
            cron_expression: cron_expr.to_string(),
            next_run,
            last_run: None,
            running: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    use crate::create_test_alloy_draft_runtime;
    use crate::error::ScriptResult;
    use crate::execution_log::ExecutionLogSink;
    use crate::model::{RhaiWorkspace, ScriptStatus};
    use crate::runner::ExecutionResult;
    use crate::storage::InMemoryStorage;

    #[derive(Default)]
    struct CapturingExecutionLog {
        entries: Mutex<Vec<(ExecutionResult, ExecutionContext)>>,
    }

    #[async_trait]
    impl ExecutionLogSink for CapturingExecutionLog {
        async fn record_result(
            &self,
            result: &ExecutionResult,
            ctx: &ExecutionContext,
        ) -> ScriptResult<()> {
            self.entries
                .lock()
                .expect("execution log lock should not be poisoned")
                .push((result.clone(), ctx.clone()));
            Ok(())
        }
    }

    #[tokio::test]
    async fn scheduler_tick_persists_execution_log_with_script_tenant() {
        let storage = Arc::new(InMemoryStorage::new());
        let execution_log = Arc::new(CapturingExecutionLog::default());
        let executor = ScriptExecutor::new(create_test_alloy_draft_runtime(), Arc::clone(&storage))
            .with_execution_log(execution_log.clone());
        let scheduler = Scheduler::new(executor, Arc::clone(&storage));

        let mut script = Script::new(
            "scheduled_audit_smoke",
            RhaiWorkspace::single_source("40 + 2"),
            ScriptTrigger::Cron {
                expression: "0 0 0 1 1 * 2099".to_string(),
            },
        );
        script.status = ScriptStatus::Active;
        let script_id = script.id;
        let tenant_id = script.tenant_id;
        storage.save(script).await.unwrap();

        scheduler.jobs.write().await.insert(
            script_id,
            ScheduledJob {
                script_id,
                script_name: "scheduled_audit_smoke".to_string(),
                cron_expression: "0 0 0 1 1 * 2099".to_string(),
                next_run: Utc::now() - chrono::Duration::seconds(1),
                last_run: None,
                running: false,
            },
        );

        scheduler.tick().await;

        let entries = execution_log
            .entries
            .lock()
            .expect("execution log lock should not be poisoned");
        assert_eq!(entries.len(), 1);
        let (result, ctx) = &entries[0];
        assert_eq!(result.script_id, script_id);
        assert_eq!(result.phase, ExecutionPhase::Scheduled);
        assert_eq!(ctx.phase, ExecutionPhase::Scheduled);
        let tenant_id_str = tenant_id.to_string();
        assert_eq!(ctx.tenant_id.as_deref(), Some(tenant_id_str.as_str()));
        assert!(result.is_success());
    }

    #[tokio::test]
    async fn scheduler_tick_collects_expired_deleted_evidence() {
        let storage = Arc::new(InMemoryStorage::new());
        let execution_log = Arc::new(CapturingExecutionLog::default());
        let executor = ScriptExecutor::new(create_test_alloy_draft_runtime(), Arc::clone(&storage))
            .with_execution_log(execution_log);
        let scheduler = Scheduler::new(executor, Arc::clone(&storage));
        let script = storage
            .save(Script::new(
                "retention_tick_subject",
                RhaiWorkspace::single_source("40 + 2"),
                ScriptTrigger::Manual,
            ))
            .await
            .expect("retention subject should save");
        storage
            .delete(crate::ScriptDeletionCommand {
                script_id: script.id,
                expected_revision: script.version,
                actor_id: "scheduler-test".into(),
                reason: "The retention test draft was deleted.".into(),
                idempotency_key: uuid::Uuid::new_v4(),
            })
            .await
            .expect("deletion should retain evidence first");
        storage
            .set_deleted_evidence_deadline(script.id, Utc::now() - ChronoDuration::seconds(1))
            .await
            .expect("test should expire retained evidence");

        scheduler.tick().await;

        let mut replacement = Script::new(
            "retention_tick_replacement",
            RhaiWorkspace::single_source("43 + 2"),
            ScriptTrigger::Manual,
        );
        replacement.id = script.id;
        replacement.tenant_id = script.tenant_id;
        storage
            .save(replacement)
            .await
            .expect("scheduler reaper should release the purged draft ID");
    }
}
