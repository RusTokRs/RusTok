use std::str::FromStr;
use std::sync::Arc;

use cron::Schedule;
use rustok_runtime::{
    HostRuntimeContext, ModuleWorkError, ModuleWorkPoller, ModuleWorkRegistration,
    ModuleWorkScheduler,
};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, QuerySelect};
use tokio::sync::{Mutex, watch};
use tokio::task::{JoinHandle, JoinSet};
use tracing::{error, warn};

use crate::entities::{WorkflowEntity, WorkflowStatus, workflow};
use crate::services::cron_durable::{
    MAX_ACTIVE_EXECUTIONS, MAX_PENDING_FIRINGS_PER_TICK, claim_firing, enqueue_due_slots,
    execute_claim, pending_firings_after, quarantine_stale_attempts,
};
use crate::services::{WorkflowEngine, WorkflowService};

pub const WORKFLOW_CRON_WORKER: &str = "workflow_cron";

/// Owner-side bounded cron and continuation poll. The generic runtime owns
/// polling cadence and shutdown; Workflow owns durable execution claims.
pub struct WorkflowCronScheduler {
    db: DatabaseConnection,
    engine: Arc<WorkflowEngine>,
    service: Arc<WorkflowService>,
    state: Mutex<PollState>,
}

#[derive(Default)]
struct PollState {
    executions: JoinSet<()>,
    workflow_cursor: Option<uuid::Uuid>,
    tenant_cursor: Option<uuid::Uuid>,
    pending_cursor: Option<(chrono::DateTime<chrono::FixedOffset>, uuid::Uuid)>,
}

pub(crate) struct WorkflowWorkRegistration;

#[async_trait::async_trait]
impl ModuleWorkRegistration for WorkflowWorkRegistration {
    async fn register(
        &self,
        host: &HostRuntimeContext,
        scheduler: &ModuleWorkScheduler,
    ) -> Result<(), ModuleWorkError> {
        if !scheduler.worker_enabled(WORKFLOW_CRON_WORKER) {
            return Ok(());
        }
        let events = host
            .shared_get::<rustok_core::events::TransactionalEventBus>()
            .ok_or_else(|| {
                ModuleWorkError::Handler(
                    "Workflow requires the host transactional event bus".into(),
                )
            })?;
        let extensions = host
            .shared_get::<Arc<rustok_core::ModuleRuntimeExtensions>>()
            .ok_or_else(|| {
                ModuleWorkError::Handler("Workflow requires finalized module extensions".into())
            })?;
        let poller = WorkflowCronScheduler::with_event_bus(host.db_clone(), Some(events))
            .with_extensions(&extensions);
        poller.validate_persistence().await.map_err(|error| {
            ModuleWorkError::Source(format!(
                "Workflow cron durable storage is not initialized: {error}"
            ))
        })?;
        scheduler.register_poller(Arc::new(poller)).await
    }
}

#[async_trait::async_trait]
impl ModuleWorkPoller for WorkflowCronScheduler {
    fn worker_slug(&self) -> &'static str {
        WORKFLOW_CRON_WORKER
    }

    async fn poll(&self, stop: &watch::Receiver<bool>) -> Result<(), ModuleWorkError> {
        let mut state = self.state.lock().await;
        let PollState {
            executions,
            workflow_cursor,
            tenant_cursor,
            pending_cursor,
        } = &mut *state;
        while let Some(result) = executions.try_join_next() {
            observe_cron_execution_result(result);
        }
        if *stop.borrow() {
            return Ok(());
        }
        self.tick(
            executions,
            Some(stop),
            workflow_cursor,
            tenant_cursor,
            pending_cursor,
        )
        .await
        .map_err(|error| ModuleWorkError::Source(error.to_string()))
    }

    async fn drain(&self) {
        let mut state = self.state.lock().await;
        drain_cron_executions(&mut state.executions).await;
    }
}

impl WorkflowCronScheduler {
    pub fn with_extensions(mut self, extensions: &rustok_core::ModuleRuntimeExtensions) -> Self {
        self.engine = Arc::new((*self.engine).clone().with_extensions(extensions));
        self
    }

    pub fn new(db: DatabaseConnection) -> Self {
        Self::with_event_bus(db, None)
    }

    pub fn with_event_bus(
        db: DatabaseConnection,
        events: Option<rustok_core::events::TransactionalEventBus>,
    ) -> Self {
        let engine = Arc::new(WorkflowEngine::new(db.clone()).with_event_bus(events));
        let service = Arc::new(WorkflowService::new(db.clone()));
        Self {
            db,
            engine,
            service,
            state: Mutex::new(PollState::default()),
        }
    }

    /// Validate the Workflow-owned cursor/firing schema before publishing the
    /// host scheduler handle. A missing migration is a fatal readiness error.
    pub async fn validate_persistence(&self) -> crate::error::WorkflowResult<()> {
        crate::services::cron_durable::verify_cron_schema(&self.db).await?;
        WorkflowEngine::due_tenants(&self.db, 1).await?;
        Ok(())
    }

    /// Standalone compatibility entry point. Uses the same generic runtime
    /// scheduler rather than a Workflow-owned polling loop.
    pub fn start(self) -> JoinHandle<()> {
        let (keepalive, stop) = watch::channel(false);
        tokio::spawn(async move {
            let _keepalive = keepalive;
            self.run_standalone(stop).await;
        })
    }

    pub fn start_with_stop(self, stop: watch::Receiver<bool>) -> JoinHandle<()> {
        tokio::spawn(async move { self.run_standalone(stop).await })
    }

    async fn run_standalone(self, stop: watch::Receiver<bool>) {
        if *stop.borrow() {
            return;
        }
        if let Err(error) = self.validate_persistence().await {
            error!(%error, "Workflow cron scheduler cannot run without durable owner storage");
            return;
        }
        let scheduler = ModuleWorkScheduler::new();
        if let Err(error) = scheduler.register_poller(Arc::new(self)).await {
            error!(%error, "Workflow schedule registration failed");
            return;
        }
        scheduler
            .run_until_stopped(stop, std::time::Duration::from_secs(1))
            .await;
    }

    async fn tick(
        &self,
        executions: &mut JoinSet<()>,
        stop_rx: Option<&watch::Receiver<bool>>,
        workflow_cursor: &mut Option<uuid::Uuid>,
        tenant_cursor: &mut Option<uuid::Uuid>,
        pending_cursor: &mut Option<(chrono::DateTime<chrono::FixedOffset>, uuid::Uuid)>,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        const WORKFLOW_PAGE_SIZE: u64 = 100;
        // Reserve at most half the available capacity for continuations.
        // Move the keyset cursor even when a tenant is currently disabled.
        let slots = MAX_ACTIVE_EXECUTIONS
            .saturating_sub(executions.len())
            .div_ceil(2);
        if slots > 0 {
            let tenants =
                WorkflowEngine::due_tenants_after(&self.db, *tenant_cursor, slots as u64).await?;
            *tenant_cursor = tenants.last().copied();
            for tenant in tenants {
                if stop_rx.is_some_and(|rx| *rx.borrow()) {
                    return Ok(());
                }
                match self.engine.modules_enabled(tenant, &["workflow"]).await {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(error) => {
                        error!(tenant_id = %tenant, %error, "Skipping tenant with unavailable Workflow policy");
                        continue;
                    }
                }
                let engine = Arc::clone(&self.engine);
                executions.spawn(async move {
                    if let Err(error) = engine.recover_due(tenant, 16).await {
                        error!(%tenant,%error,"Workflow recovery failed");
                    }
                });
            }
        }
        let now = chrono::Utc::now();

        // Bounded keyset pagination gives every active tenant's workflow a
        // turn without materializing the entire deployment on each tick.
        let mut select = WorkflowEntity::find()
            .filter(workflow::Column::Status.eq(WorkflowStatus::Active.to_string()))
            .order_by_asc(workflow::Column::Id)
            .limit(WORKFLOW_PAGE_SIZE);
        if let Some(after) = workflow_cursor {
            select = select.filter(workflow::Column::Id.gt(*after));
        }
        let workflows = select.all(&self.db).await?;
        if let Some(last) = workflows.last() {
            *workflow_cursor = Some(last.id);
        } else {
            *workflow_cursor = None;
        }

        for wf in workflows {
            if stop_rx.is_some_and(|rx| *rx.borrow()) {
                break;
            }
            let trigger = &wf.trigger_config;
            if trigger.get("type").and_then(|v| v.as_str()) != Some("cron") {
                continue;
            }
            match self.engine.author_enabled(wf.tenant_id).await {
                Ok(true) => {}
                Ok(false) => continue,
                Err(error) => {
                    error!(tenant_id = %wf.tenant_id, workflow_id = %wf.id, %error,
                        "Skipping cron definition with unavailable author policy");
                    continue;
                }
            }
            let expr = match trigger.get("expression").and_then(|v| v.as_str()) {
                Some(expression) => expression,
                None => {
                    warn!(workflow_id = %wf.id, "Cron trigger missing expression");
                    continue;
                }
            };
            let schedule = match Schedule::from_str(expr) {
                Ok(schedule) => schedule,
                Err(error) => {
                    warn!(workflow_id = %wf.id, %error, "Invalid cron expression");
                    continue;
                }
            };
            if let Err(error) = enqueue_due_slots(&self.db, &wf, expr, &schedule, now).await {
                // Failed transaction leaves cursor and firings unadvanced.
                // Retry this schedule on the next bounded scan.
                error!(workflow_id = %wf.id, %error, "Durable cron slot enqueue failed");
            }
        }

        // Quarantine expired attempts without replay. Time alone cannot prove
        // that a remote HTTP/notify effect has not already been accepted.
        if !stop_rx.is_some_and(|rx| *rx.borrow()) {
            match quarantine_stale_attempts(&self.db, now).await {
                Ok(count) if count > 0 => warn!(
                    count,
                    "Workflow cron attempts require operator reconciliation"
                ),
                Ok(_) => {}
                Err(error) => error!(%error, "Workflow cron stale-attempt scan failed"),
            }
        }

        // Claim is a DB CAS. A second replica seeing the same pending row
        // cannot spawn a duplicate execution. Reconciliation-required attempts
        // are never selected by this query.
        let capacity = MAX_ACTIVE_EXECUTIONS.saturating_sub(executions.len());
        if capacity == 0 || stop_rx.is_some_and(|rx| *rx.borrow()) {
            return Ok(());
        }
        let pending = pending_firings_after(
            &self.db,
            (capacity as u64).min(MAX_PENDING_FIRINGS_PER_TICK),
            *pending_cursor,
        )
        .await?;
        *pending_cursor = pending.last().map(|item| (item.scheduled_at, item.id));
        for item in pending {
            if stop_rx.is_some_and(|rx| *rx.borrow()) {
                break;
            }
            let token = match claim_firing(&self.db, &item, chrono::Utc::now()).await {
                Ok(Some(token)) => token,
                Ok(None) => continue,
                Err(error) => {
                    error!(firing_id = %item.id, %error, "Workflow cron claim failed");
                    continue;
                }
            };
            // The durable claim is the admission point: this owner must
            // supervise the newly accepted operation to completion.
            let engine = Arc::clone(&self.engine);
            let service = Arc::clone(&self.service);
            let db = self.db.clone();
            executions.spawn(async move {
                if let Err(error) = execute_claim(&db, &engine, &service, item, token).await {
                    error!(%error, "Workflow cron execution requires recovery inspection");
                }
            });
        }
        Ok(())
    }
}

/// Observe failures even when an execution panics instead of returning an
/// ordinary WorkflowResult. A completed task may be reaped on the next tick.
fn observe_cron_execution_result(result: Result<(), tokio::task::JoinError>) {
    if let Err(error) = result
        && !error.is_cancelled()
    {
        error!(?error, "Cron workflow execution task failed");
    }
}

async fn drain_cron_executions(executions: &mut JoinSet<()>) {
    while let Some(result) = executions.join_next().await {
        observe_cron_execution_result(result);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    struct OneUnavailableTenant(uuid::Uuid);

    #[async_trait::async_trait]
    impl rustok_api::module_policy::ModuleEffectivePolicyReader for OneUnavailableTenant {
        async fn resolve(
            &self,
            tenant_id: uuid::Uuid,
        ) -> Result<
            rustok_api::module_policy::ModuleEffectivePolicyView,
            rustok_api::module_policy::ModuleEffectivePolicyReaderError,
        > {
            use rustok_api::module_policy::{
                ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReaderError,
                ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView,
            };
            if tenant_id == self.0 {
                return Err(ModuleEffectivePolicyReaderError::Unavailable);
            }
            Ok(ModuleEffectivePolicyView {
                policy_revision: "fixture".into(),
                decisions: ["workflow", "test-author"]
                    .into_iter()
                    .map(|slug| ModuleEffectivePolicyDecisionView {
                        module_slug: slug.into(),
                        enabled: true,
                        selection_source: ModuleEffectivePolicySelectionSource::TenantOverride,
                        policy_revision: "fixture".into(),
                        denial_reasons: vec![],
                    })
                    .collect(),
            })
        }
    }

    #[tokio::test]
    async fn unavailable_tenant_does_not_block_later_cron_definitions_or_claims() {
        use crate::entities::workflow_cron_firing as firing;
        use sea_orm::{ActiveModelTrait, Database, Set};
        use sea_orm_migration::SchemaManager;
        use uuid::Uuid;
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for migration in crate::migrations::migrations() {
            migration.up(&SchemaManager::new(&db)).await.unwrap();
        }
        let bad = Uuid::new_v4();
        let good = Uuid::new_v4();
        let seeded = (chrono::Utc::now() - chrono::Duration::minutes(3)).fixed_offset();
        // Deterministic ID order places the failed policy lookup first.
        for (id, tenant) in [(Uuid::from_u128(1), bad), (Uuid::from_u128(2), good)] {
            workflow::ActiveModel {
                id: Set(id),
                tenant_id: Set(tenant),
                name: Set(format!("Cron {tenant}")),
                description: Set(None),
                status: Set(WorkflowStatus::Active),
                trigger_config: Set(serde_json::json!({"type":"cron","expression":"0 * * * * *"})),
                created_by: Set(None),
                created_at: Set(seeded),
                updated_at: Set(seeded),
                failure_count: Set(0),
                auto_disabled_at: Set(None),
                webhook_slug: Set(None),
                webhook_secret: Set(None),
            }
            .insert(&db)
            .await
            .unwrap();
        }
        let mut extensions = crate::scenario::test_extensions();
        extensions.insert(
            rustok_api::module_policy::SharedModuleEffectivePolicyReader(Arc::new(
                OneUnavailableTenant(bad),
            )),
        );
        let scheduler = WorkflowCronScheduler::new(db.clone()).with_extensions(&extensions);
        let (_stop, rx) = watch::channel(false);
        scheduler.poll(&rx).await.unwrap();
        scheduler.drain().await;
        let rows = firing::Entity::find().all(&db).await.unwrap();
        assert!(!rows.is_empty());
        assert!(
            rows.iter()
                .all(|row| row.tenant_id == good && row.status == firing::COMPLETED)
        );
    }

    #[tokio::test]
    async fn registry_publishes_workflow_poll_and_disabled_worker_needs_no_storage() {
        let extensions = rustok_core::ModuleRegistry::new()
            .register(crate::WorkflowModule)
            .build_runtime_extensions()
            .unwrap();
        let registrations = extensions
            .get::<rustok_runtime::ModuleWorkRegistrations>()
            .unwrap();
        let host = HostRuntimeContext::new(DatabaseConnection::default());
        let disabled =
            ModuleWorkScheduler::new().with_disabled_workers([WORKFLOW_CRON_WORKER.to_owned()]);
        registrations.register_all(&host, &disabled).await.unwrap();
        assert!(disabled.is_empty().await);
        let enabled = ModuleWorkScheduler::new();
        assert!(registrations.register_all(&host, &enabled).await.is_err());
        assert!(enabled.is_empty().await);
    }

    #[tokio::test]
    async fn graceful_cron_drain_waits_for_accepted_work() {
        let mut executions = JoinSet::new();
        let (started_tx, started_rx) = oneshot::channel::<()>();
        let (finish_tx, finish_rx) = oneshot::channel::<()>();
        executions.spawn(async move {
            started_tx.send(()).expect("execution entered");
            finish_rx.await.expect("execution allowed to finish");
        });
        started_rx.await.expect("execution started");

        let drain = tokio::spawn(async move {
            drain_cron_executions(&mut executions).await;
        });
        tokio::task::yield_now().await;
        assert!(!drain.is_finished(), "a started execution must be joined");
        finish_tx.send(()).expect("release execution");
        tokio::time::timeout(tokio::time::Duration::from_secs(2), drain)
            .await
            .expect("drain completes")
            .expect("drain task joins");
    }

    #[tokio::test]
    async fn pre_signaled_cron_shutdown_does_not_admit_a_tick() {
        let (stop, stop_rx) = watch::channel(true);
        let scheduler = WorkflowCronScheduler::new(DatabaseConnection::default());
        let handle = scheduler.start_with_stop(stop_rx);
        tokio::time::timeout(tokio::time::Duration::from_secs(2), handle)
            .await
            .expect("scheduler observes pre-signaled stop")
            .expect("scheduler exits without database access");
        drop(stop);
    }
}
