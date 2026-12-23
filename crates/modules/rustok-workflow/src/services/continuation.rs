//! Restartable non-cron executions. Claim the current generation in a short
//! transaction, journal intent, then release the DB before invoking any owner.
//! A crashed dispatch is never evidence that an external effect is safe to retry.
use std::collections::HashSet;

use chrono::{DateTime, Duration, FixedOffset, Utc};
use rustok_events::WorkflowSignalEvent;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Set, TransactionTrait, sea_query::Expr,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::engine::{
    ScenarioAdmission, StepAttempt, WorkflowEngine, WorkflowEventOrigin, potentially_external_step,
    validate_step_timeout_ms,
};
use crate::entities::{
    ExecutionStatus, OnError, StepExecutionStatus, StepType, WorkflowStatus, WorkflowStep,
    workflow_continuation as cursor, workflow_execution as execution,
    workflow_step_execution as receipt,
};
use crate::error::{WorkflowError, WorkflowResult};
use crate::steps::{StepContext, StepOutput};

type Time = DateTime<FixedOffset>;

#[derive(Serialize, Deserialize)]
struct Plan {
    steps: Vec<WorkflowStep>,
    origin: WorkflowEventOrigin,
    native_digest: Option<String>,
    author: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Progress {
    position: usize,
    attempts: u32,
    phase: Phase,
    confirmed: Vec<usize>,
    compensating: Option<Compensation>,
    // due_at doubles as the worker's next poll time. Preserve the original
    // wait deadline when authority withdrawal makes a due wait back off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    deferred_wait_deadline: Option<Time>,
}

#[derive(Serialize, Deserialize)]
struct Compensation {
    status: ExecutionStatus,
    reason: String,
    steps: Vec<WorkflowStep>,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Phase {
    #[default]
    Ready,
    Retry(Uuid),
    Running(Uuid),
    Timer(Uuid),
    Signal(Uuid),
}

impl Phase {
    fn receipt(self) -> Option<Uuid> {
        match self {
            Self::Ready => None,
            Self::Retry(id) | Self::Running(id) | Self::Timer(id) | Self::Signal(id) => Some(id),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Retry(_) => "retry",
            Self::Running(_) => "running",
            Self::Timer(_) => "timer",
            Self::Signal(_) => "signal",
        }
    }
}

pub(super) fn effect_key(tenant: Uuid, execution: Uuid, step: Uuid) -> String {
    format!("workflow:{tenant}:{execution}:{step}")
}

fn invalid(reason: &str) -> WorkflowError {
    WorkflowError::InvalidStepConfig(reason.to_owned())
}

fn delay_ms(step: &WorkflowStep) -> WorkflowResult<i64> {
    match (
        step.config.get("delay_ms"),
        step.config.get("duration_seconds"),
    ) {
        (Some(ms), None) => ms.as_i64(),
        (None, Some(seconds)) => seconds.as_i64().and_then(|n| n.checked_mul(1000)),
        _ => None,
    }
    .filter(|ms| (0..=31_536_000_000).contains(ms))
    .ok_or_else(|| {
        invalid("delay requires delay_ms or duration_seconds in the range 0 to 365 days")
    })
}

fn signal_name(step: &WorkflowStep) -> WorkflowResult<&str> {
    let signal = step
        .config
        .get("signal")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("wait_for_signal requires signal"))?;
    WorkflowSignalEvent::validate_signal(signal).map_err(|error| invalid(&error.to_string()))?;
    Ok(signal)
}

pub(crate) fn validate_wait(step: &WorkflowStep) -> WorkflowResult<()> {
    match step.step_type {
        StepType::Delay => {
            delay_ms(step)?;
        }
        StepType::WaitForSignal => {
            signal_name(step)?;
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn retry_policy(step: &WorkflowStep) -> WorkflowResult<(u32, u64)> {
    if step.on_error != OnError::Retry {
        return Ok((0, 0));
    }
    let bounded = |key: &str, default: u64, max: u64| match step.config.get(key) {
        None => Ok(default),
        Some(n) => n
            .as_u64()
            .filter(|v| *v <= max)
            .ok_or_else(|| invalid(&format!("{key} must be an integer from 0 to {max}"))),
    };
    Ok((
        bounded("max_retries", 3, 10)? as u32,
        bounded("retry_base_ms", 1000, 300_000)?,
    ))
}

impl WorkflowEngine {
    pub(super) async fn execute_native(
        &self,
        workflow_id: Uuid,
        tenant_id: Uuid,
        trigger_event_id: Option<Uuid>,
        steps: Vec<WorkflowStep>,
        initial_context: Value,
        actor_id: Uuid,
    ) -> WorkflowResult<Uuid> {
        self.admit(
            workflow_id,
            tenant_id,
            trigger_event_id,
            steps,
            initial_context,
            WorkflowEventOrigin {
                actor_id: Some(actor_id),
                ..Default::default()
            },
            true,
            ScenarioAdmission::default(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn admit(
        &self,
        workflow_id: Uuid,
        tenant_id: Uuid,
        trigger_event_id: Option<Uuid>,
        steps: Vec<WorkflowStep>,
        initial_context: Value,
        origin: WorkflowEventOrigin,
        native: bool,
        admission: ScenarioAdmission,
    ) -> WorkflowResult<Uuid> {
        if tenant_id.is_nil()
            || workflow_id.is_nil()
            || trigger_event_id.is_some_and(|id| id.is_nil())
        {
            return Err(WorkflowError::NotFound(workflow_id));
        }
        let native_digest = if native {
            Some(hex::encode(Sha256::digest(serde_json::to_vec(&(
                origin.actor_id,
                &initial_context,
                &steps,
            ))?)))
        } else {
            None
        };
        if let Some(event) = trigger_event_id
            && let Some(id) = self
                .replay(tenant_id, workflow_id, event, &native_digest)
                .await?
        {
            return Ok(id);
        }
        if !native && self.author.is_some() && !self.author_enabled(tenant_id).await? {
            return Err(WorkflowError::NotActive(
                "Scenario author unavailable".into(),
            ));
        }
        let mut ids = HashSet::new();
        for step in &steps {
            if step.workflow_id != workflow_id || step.id.is_nil() || !ids.insert(step.id) {
                return Err(invalid(
                    "step identity is invalid, duplicated or belongs to another workflow",
                ));
            }
            validate_step_timeout_ms(step.timeout_ms)?;
            validate_wait(step)?;
            retry_policy(step)?;
            if !native && step.step_type == StepType::Activity {
                return Err(invalid("only a native process may dispatch an activity"));
            }
            if step.step_type == StepType::EmitEvent {
                crate::steps::emit_event::signal_name(&step.config)?;
            }
            // Fail before the first effect if a later provider was omitted
            // from this distribution. Dispatch still checks current authority.
            if !matches!(
                step.step_type,
                StepType::Activity | StepType::Delay | StepType::WaitForSignal
            ) && !self.steps.contains_key(&step.step_type.to_string())
            {
                return Err(WorkflowError::UnknownStepType(step.step_type.to_string()));
            }
        }
        let id = Uuid::new_v4();
        let now = Utc::now().fixed_offset();
        let tx = self.db.begin().await?;
        // Serialize with deletion. A child row cannot be added between the
        // owner's unresolved-receipt check and a cascading delete.
        let definition =
            super::workflow_service::lock_workflow_for_update(&tx, tenant_id, workflow_id).await?;
        if (definition.trigger_config["type"] == "process") != native {
            return Err(invalid(
                "process and scenario admission cannot be interchanged",
            ));
        }
        // Status, trigger configuration (including webhook secret) and steps
        // were selected before acquiring this lock. Every definition edit
        // advances the revision under the same lock. Never admit a plan or
        // previously authenticated trigger after that revision has changed.
        if admission
            .revision
            .is_some_and(|revision| revision != definition.updated_at)
        {
            return Err(WorkflowError::NotActive(
                "definition changed before admission; retry selection".into(),
            ));
        }
        if (native || !admission.force) && definition.status != WorkflowStatus::Active {
            return Err(WorkflowError::NotActive(definition.status.to_string()));
        }
        let row = execution::ActiveModel {
            id: Set(id),
            workflow_id: Set(workflow_id),
            tenant_id: Set(tenant_id),
            trigger_event_id: Set(trigger_event_id),
            status: Set(ExecutionStatus::Running),
            context: Set(initial_context),
            error: Set(None),
            started_at: Set(now),
            completed_at: Set(None),
        };
        if let Err(err) = row.insert(&tx).await {
            tx.rollback().await?;
            if let Some(event) = trigger_event_id
                && let Some(id) = self
                    .replay(tenant_id, workflow_id, event, &native_digest)
                    .await?
            {
                return Ok(id);
            }
            return Err(err.into());
        }
        cursor::ActiveModel {
            execution_id: Set(id),
            tenant_id: Set(tenant_id),
            plan: Set(serde_json::to_value(Plan {
                steps,
                origin,
                native_digest,
                author: if native {
                    None
                } else {
                    self.author.map(|a| a.slug().to_owned())
                },
            })?),
            progress: Set(serde_json::to_value(Progress::default())?),
            active: Set(true),
            generation: Set(0),
            due_at: Set(Some(now)),
        }
        .insert(&tx)
        .await?;
        tx.commit().await?;
        self.advance(tenant_id, id).await?;
        Ok(id)
    }

    async fn replay(
        &self,
        tenant: Uuid,
        workflow_id: Uuid,
        event: Uuid,
        digest: &Option<String>,
    ) -> WorkflowResult<Option<Uuid>> {
        let Some(run) = execution::Entity::find()
            .filter(execution::Column::TenantId.eq(tenant))
            .filter(execution::Column::WorkflowId.eq(workflow_id))
            .filter(execution::Column::TriggerEventId.eq(event))
            .one(&self.db)
            .await?
        else {
            return Ok(None);
        };
        let row = load_cursor(&self.db, tenant, run.id).await?;
        if let Some(row) = &row {
            let plan: Plan = serde_json::from_value(row.plan.clone())?;
            if &plan.native_digest != digest {
                return Err(invalid(
                    "command identity already used with a different actor, input or plan",
                ));
            }
        } else if digest.is_some() {
            return Err(WorkflowError::ExecutionOutcomeUncertain(run.id));
        }
        if run.status == ExecutionStatus::ReconciliationRequired
            || (run.status == ExecutionStatus::Running && row.is_none())
        {
            return Err(WorkflowError::ExecutionOutcomeUncertain(run.id));
        }
        Ok(Some(run.id))
    }

    pub async fn due_tenants(db: &DatabaseConnection, limit: u64) -> WorkflowResult<Vec<Uuid>> {
        Self::due_tenants_after(db, None, limit).await
    }

    /// Keyset traversal lets a scheduler move past disabled tenants that still
    /// own overdue executions. Restart from None after the last page.
    pub async fn due_tenants_after(
        db: &DatabaseConnection,
        after: Option<Uuid>,
        limit: u64,
    ) -> WorkflowResult<Vec<Uuid>> {
        let mut query = cursor::Entity::find()
            .select_only()
            .column(cursor::Column::TenantId)
            .filter(cursor::Column::DueAt.lte(Utc::now().fixed_offset()));
        if let Some(tenant) = after {
            query = query.filter(cursor::Column::TenantId.gt(tenant));
        }
        Ok(query
            .distinct()
            .order_by_asc(cursor::Column::TenantId)
            .limit(limit.min(1024))
            .into_tuple()
            .all(db)
            .await?)
    }

    pub async fn recover_due(&self, tenant: Uuid, limit: u64) -> WorkflowResult<u64> {
        let ids: Vec<Uuid> = cursor::Entity::find()
            .select_only()
            .column(cursor::Column::ExecutionId)
            .filter(cursor::Column::TenantId.eq(tenant))
            .filter(cursor::Column::DueAt.lte(Utc::now().fixed_offset()))
            .order_by_asc(cursor::Column::DueAt)
            .order_by_asc(cursor::Column::ExecutionId)
            .limit(limit.min(100))
            .into_tuple()
            .all(&self.db)
            .await?;
        let mut count = 0;
        let mut first_error = None;
        for id in ids {
            match self.advance(tenant, id).await {
                Ok(true) => count += 1,
                Ok(false) => {}
                Err(err) => {
                    tracing::error!(execution_id = %id, error = %err, "Workflow recovery failed");
                    first_error.get_or_insert(err);
                }
            }
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(count)
    }

    /// Review metadata is visible to journal readers. Evidence stays with the owner.
    pub(crate) async fn execution_review(
        &self,
        tenant: Uuid,
        id: Uuid,
    ) -> WorkflowResult<Option<Value>> {
        let Some(row) = load_cursor(&self.db, tenant, id)
            .await?
            .filter(|r| !r.active)
        else {
            return Ok(None);
        };
        if let Some(review) = row.progress.get("review") {
            return Ok(Some(
                json!({"pending": false, "actor_id": review["actor_id"], "closed_at": review["closed_at"]}),
            ));
        }
        let pending = execution::Entity::find_by_id(id)
            .filter(execution::Column::TenantId.eq(tenant))
            .filter(execution::Column::Status.eq(ExecutionStatus::ReconciliationRequired))
            .one(&self.db)
            .await?
            .is_some();
        Ok(pending.then(|| json!({"pending":true})))
    }

    /// A human has accounted for the effects. Never fabricate the missing
    /// activity output, run a compensator or re-dispatch the ambiguous step.
    pub(crate) async fn close_interrupted(
        &self,
        tenant: Uuid,
        id: Uuid,
        actor: Uuid,
        evidence: &str,
        prior_worker_fenced: bool,
    ) -> WorkflowResult<bool> {
        let evidence = evidence.trim();
        if tenant.is_nil()
            || actor.is_nil()
            || !prior_worker_fenced
            || !(32..=2048).contains(&evidence.len())
            || evidence.contains('\0')
        {
            return Err(invalid(
                "Review requires a fenced worker and bounded operator evidence",
            ));
        }
        let Some(mut row) = load_cursor(&self.db, tenant, id)
            .await?
            .filter(|r| !r.active)
        else {
            return Ok(false);
        };
        let progress = row
            .progress
            .as_object_mut()
            .ok_or_else(|| invalid("Invalid continuation progress"))?;
        if progress.contains_key("review") {
            return Ok(false);
        }
        let now = Utc::now().fixed_offset();
        progress.insert(
            "review".into(),
            json!({"actor_id":actor,"closed_at":now,"evidence":evidence}),
        );
        let tx = self.db.begin().await?;
        let changed = execution::Entity::update_many()
            .col_expr(
                execution::Column::Status,
                Expr::value(ExecutionStatus::Failed.to_string()),
            )
            .col_expr(execution::Column::CompletedAt, Expr::value(now))
            .filter(execution::Column::Id.eq(id))
            .filter(execution::Column::TenantId.eq(tenant))
            .filter(execution::Column::Status.eq(ExecutionStatus::ReconciliationRequired))
            .exec(&tx)
            .await?
            .rows_affected;
        if changed != 1 {
            tx.rollback().await?;
            return Ok(false);
        }
        let updated = cursor::Entity::update_many()
            .col_expr(cursor::Column::Progress, Expr::value(row.progress))
            .col_expr(
                cursor::Column::Generation,
                Expr::value(
                    row.generation
                        .checked_add(1)
                        .ok_or_else(|| invalid("Generation exceeded"))?,
                ),
            )
            .filter(cursor::Column::ExecutionId.eq(id))
            .filter(cursor::Column::TenantId.eq(tenant))
            .filter(cursor::Column::Active.eq(false))
            .filter(cursor::Column::Generation.eq(row.generation))
            .exec(&tx)
            .await?
            .rows_affected;
        if updated != 1 {
            tx.rollback().await?;
            return Ok(false);
        }
        tx.commit().await?;
        Ok(true)
    }

    pub async fn pending_wait(
        &self,
        tenant: Uuid,
        execution_id: Uuid,
    ) -> WorkflowResult<Option<Value>> {
        let Some(row) = load_cursor(&self.db, tenant, execution_id)
            .await?
            .filter(|r| r.active)
        else {
            return Ok(None);
        };
        let run = Run::decode(row)?;
        if run.is_done() {
            return Ok(None);
        }
        let step = run.current()?;
        let signal = if matches!(run.progress.phase, Phase::Signal(_)) {
            Some(signal_name(step)?)
        } else {
            None
        };
        Ok(Some(json!({
            "step_id": step.id, "signal": signal, "wake_at": run.wait_deadline(),
            "phase": run.progress.phase.name(), "attempt": run.progress.attempts,
            "compensating": run.progress.compensating.is_some(),
        })))
    }

    /// The step id is part of the address. A delayed duplicate must not
    /// satisfy a later wait that happens to use the same signal name.
    pub async fn signal(
        &self,
        tenant: Uuid,
        execution_id: Uuid,
        step_id: Uuid,
        signal: &str,
        payload: Value,
    ) -> WorkflowResult<bool> {
        let Some(mut run) = Run::load(&self.db, tenant, execution_id).await? else {
            return Ok(false);
        };
        if !self.can_resume(&run).await? {
            return Ok(false);
        }
        let Phase::Signal(_) = run.progress.phase else {
            return Ok(false);
        };
        let step = run.current()?.clone();
        if step.id != step_id || signal_name(&step)? != signal {
            return Ok(false);
        }
        let Some(tx) = run.claim(&self.db).await? else {
            return Ok(false);
        };
        if run.wait_deadline().is_some_and(|time| time <= Utc::now()) {
            tx.rollback().await?;
            return Ok(false);
        }
        let message = json!({"name":signal,"payload":payload});
        let mut context = StepContext::new(run.context.clone());
        context.set("signal", message.clone());
        run.complete(&tx, &step, Ok(StepOutput::continue_with(context, message)))
            .await?;
        run.save(tx).await?;
        self.advance(tenant, execution_id).await?;
        Ok(true)
    }

    /// Once an activity has been dispatched the operator must wait for its
    /// receipt. Marking it cancelled would hide an unresolved external effect.
    pub async fn cancel(&self, tenant: Uuid, execution_id: Uuid) -> WorkflowResult<bool> {
        let Some(mut run) = Run::load(&self.db, tenant, execution_id).await? else {
            return Ok(false);
        };
        if run.progress.compensating.is_some() || matches!(run.progress.phase, Phase::Running(_)) {
            return Ok(false);
        }
        let Some(tx) = run.claim(&self.db).await? else {
            return Ok(false);
        };
        if let Some(id) = run.progress.phase.receipt() {
            update_receipt(
                &tx,
                execution_id,
                id,
                StepExecutionStatus::Skipped,
                Value::Null,
                Some("cancelled".into()),
            )
            .await?;
        }
        run.abort(ExecutionStatus::Cancelled, "cancelled".into())?;
        run.save(tx).await?;
        self.advance(tenant, execution_id).await?;
        Ok(true)
    }

    async fn can_resume(&self, run: &Run) -> WorkflowResult<bool> {
        // Native processes have no scenario author, but timers and signals
        // still require current Workflow authority just like activity dispatch.
        if run.plan.native_digest.is_some() {
            return self.modules_enabled(run.tenant, &["workflow"]).await;
        }
        let Some(author) = &run.plan.author else {
            return Ok(true);
        };
        if self.author.is_none_or(|bound| bound.slug() != author) {
            return Ok(false);
        }
        self.author_enabled(run.tenant).await
    }

    async fn advance(&self, tenant: Uuid, id: Uuid) -> WorkflowResult<bool> {
        let mut changed = false;
        while let Some(mut run) = Run::load(&self.db, tenant, id).await? {
            if run.due_at.is_none_or(|time| time > Utc::now()) {
                break;
            }
            // An already dispatched effect still needs reconciliation, even
            // after withdrawal. No new effect may start from a revoked plan.
            if !matches!(run.progress.phase, Phase::Running(_)) && !self.can_resume(&run).await? {
                if let Some(tx) = run.claim(&self.db).await? {
                    if matches!(run.progress.phase, Phase::Timer(_) | Phase::Signal(_)) {
                        run.progress.deferred_wait_deadline = run.wait_deadline();
                    }
                    run.due_at = Some(Utc::now().fixed_offset() + Duration::seconds(30));
                    run.save(tx).await?;
                }
                break;
            }
            let Some(tx) = run.claim(&self.db).await? else {
                break;
            };
            changed = true;
            if run.is_done() {
                run.finish();
                run.save(tx).await?;
                break;
            }
            let step = run.current()?.clone();
            match run.progress.phase {
                Phase::Ready | Phase::Retry(_) => {
                    let dispatch = run.start(&tx, &step).await?;
                    run.save(tx).await?;
                    if !dispatch {
                        continue;
                    }
                    // This is the only path to owner code. No database lock
                    // or lease transaction is held across that call.
                    let result = self.dispatch(&run, &step).await;
                    let Some(tx) = run.claim(&self.db).await? else {
                        return Err(WorkflowError::ExecutionOutcomeUncertain(id));
                    };
                    run.complete(&tx, &step, result).await?;
                    run.save(tx).await?;
                }
                Phase::Running(receipt_id) => {
                    // A signal and its completed receipt commit atomically.
                    // A crash before checkpointing may leave a closed receipt.
                    let recorded = receipt::Entity::find_by_id(receipt_id)
                        .filter(receipt::Column::ExecutionId.eq(id))
                        .one(&tx)
                        .await?
                        .ok_or(WorkflowError::ExecutionOutcomeUncertain(id))?;
                    let result = if step.step_type == StepType::EmitEvent
                        && recorded.status == StepExecutionStatus::Completed
                    {
                        Ok(StepOutput::continue_with(
                            StepContext::new(run.context.clone()),
                            recorded.output,
                        ))
                    } else if potentially_external_step(&step.step_type)
                        || step.step_type == StepType::Activity
                    {
                        Err(WorkflowError::ExecutionOutcomeUncertain(id))
                    } else {
                        Err(WorkflowError::StepFailed("interrupted step attempt".into()))
                    };
                    run.complete(&tx, &step, result).await?;
                    run.save(tx).await?;
                }
                Phase::Timer(_) | Phase::Signal(_) => {
                    let result = if step.step_type == StepType::Delay
                        && step.timeout_ms.is_none_or(|limit| {
                            delay_ms(&step).is_ok_and(|duration| duration <= limit)
                        }) {
                        Ok(StepOutput::continue_with(
                            StepContext::new(run.context.clone()),
                            json!({"delayed_ms":delay_ms(&step)?}),
                        ))
                    } else {
                        Err(WorkflowError::StepTimedOut {
                            step_id: step.id,
                            timeout_ms: step.timeout_ms.unwrap_or_default() as u64,
                        })
                    };
                    run.complete(&tx, &step, result).await?;
                    run.save(tx).await?;
                }
            }
        }
        Ok(changed)
    }

    async fn dispatch(&self, run: &Run, step: &WorkflowStep) -> WorkflowResult<StepOutput> {
        let mut context = StepContext::new(run.context.clone());
        context.tenant_id = Some(run.tenant);
        context.effect_key = Some(effect_key(run.tenant, run.id, step.id));
        if step.step_type == StepType::Activity {
            let actor_id = run
                .plan
                .origin
                .actor_id
                .filter(|_| run.plan.native_digest.is_some())
                .ok_or_else(|| invalid("native activity requires a native actor"))?;
            return self
                .execute_activity(run.tenant, run.id, step, context, actor_id)
                .await;
        }
        let executor = self
            .steps
            .get(&step.step_type.to_string())
            .ok_or_else(|| WorkflowError::UnknownStepType(step.step_type.to_string()))?;
        let attempt = StepAttempt {
            execution_id: run.id,
            step_execution_id: run
                .progress
                .phase
                .receipt()
                .ok_or(WorkflowError::ExecutionOutcomeUncertain(run.id))?,
            cron_fence: None,
            origin: &run.plan.origin,
        };
        self.execute_step(executor.as_ref(), step, context, &attempt)
            .await
    }
}

async fn load_cursor(
    db: &DatabaseConnection,
    tenant: Uuid,
    id: Uuid,
) -> WorkflowResult<Option<cursor::Model>> {
    Ok(cursor::Entity::find_by_id(id)
        .filter(cursor::Column::TenantId.eq(tenant))
        .one(db)
        .await?)
}

struct Run {
    id: Uuid,
    tenant: Uuid,
    generation: i64,
    due_at: Option<Time>,
    plan: Plan,
    progress: Progress,
    context: Value,
    status: ExecutionStatus,
    error: Option<String>,
}

impl Run {
    fn decode(row: cursor::Model) -> WorkflowResult<Self> {
        Ok(Self {
            id: row.execution_id,
            tenant: row.tenant_id,
            generation: row.generation,
            due_at: row.due_at,
            plan: serde_json::from_value(row.plan)?,
            progress: serde_json::from_value(row.progress)?,
            context: Value::Null,
            status: ExecutionStatus::Running,
            error: None,
        })
    }

    async fn load(db: &DatabaseConnection, tenant: Uuid, id: Uuid) -> WorkflowResult<Option<Self>> {
        load_cursor(db, tenant, id)
            .await?
            .filter(|row| row.active)
            .map(Self::decode)
            .transpose()
    }

    fn steps(&self) -> &[WorkflowStep] {
        self.progress
            .compensating
            .as_ref()
            .map_or(&self.plan.steps, |c| &c.steps)
    }

    fn current(&self) -> WorkflowResult<&WorkflowStep> {
        self.steps()
            .get(self.progress.position)
            .ok_or(WorkflowError::ExecutionOutcomeUncertain(self.id))
    }

    fn wait_deadline(&self) -> Option<Time> {
        self.progress.deferred_wait_deadline.or(self.due_at)
    }

    fn is_done(&self) -> bool {
        self.progress.position == self.steps().len()
    }

    async fn claim(
        &mut self,
        db: &DatabaseConnection,
    ) -> WorkflowResult<Option<DatabaseTransaction>> {
        let tx = db.begin().await?;
        let next = self
            .generation
            .checked_add(1)
            .ok_or(WorkflowError::ExecutionOutcomeUncertain(self.id))?;
        let count = cursor::Entity::update_many()
            .col_expr(cursor::Column::Generation, Expr::value(next))
            .filter(cursor::Column::ExecutionId.eq(self.id))
            .filter(cursor::Column::TenantId.eq(self.tenant))
            .filter(cursor::Column::Generation.eq(self.generation))
            .filter(cursor::Column::Active.eq(true))
            .exec(&tx)
            .await?
            .rows_affected;
        if count != 1 {
            tx.rollback().await?;
            return Ok(None);
        }
        self.generation = next;
        self.context = execution::Entity::find_by_id(self.id)
            .filter(execution::Column::TenantId.eq(self.tenant))
            .filter(execution::Column::Status.eq(ExecutionStatus::Running.to_string()))
            .one(&tx)
            .await?
            .ok_or(WorkflowError::ExecutionOutcomeUncertain(self.id))?
            .context;
        Ok(Some(tx))
    }

    async fn save(&self, tx: DatabaseTransaction) -> WorkflowResult<()> {
        let active = self.status == ExecutionStatus::Running;
        let completed_at = (!active).then(|| Utc::now().fixed_offset());
        let changed = execution::Entity::update_many()
            .col_expr(
                execution::Column::Context,
                Expr::value(self.context.clone()),
            )
            .col_expr(
                execution::Column::Status,
                Expr::value(self.status.to_string()),
            )
            .col_expr(execution::Column::Error, Expr::value(self.error.clone()))
            .col_expr(execution::Column::CompletedAt, Expr::value(completed_at))
            .filter(execution::Column::Id.eq(self.id))
            .filter(execution::Column::TenantId.eq(self.tenant))
            .filter(execution::Column::Status.eq(ExecutionStatus::Running.to_string()))
            .exec(&tx)
            .await?
            .rows_affected;
        let updated = cursor::Entity::update_many()
            .col_expr(cursor::Column::Active, Expr::value(active))
            .col_expr(
                cursor::Column::Progress,
                Expr::value(serde_json::to_value(&self.progress)?),
            )
            .col_expr(
                cursor::Column::DueAt,
                Expr::value(if active { self.due_at } else { None }),
            )
            .filter(cursor::Column::ExecutionId.eq(self.id))
            .filter(cursor::Column::TenantId.eq(self.tenant))
            .filter(cursor::Column::Generation.eq(self.generation))
            .exec(&tx)
            .await?
            .rows_affected;
        if changed != 1 || updated != 1 {
            return Err(WorkflowError::ExecutionOutcomeUncertain(self.id));
        }
        tx.commit().await?;
        if self.status == ExecutionStatus::ReconciliationRequired {
            return Err(WorkflowError::ExecutionOutcomeUncertain(self.id));
        }
        Ok(())
    }

    async fn start(
        &mut self,
        tx: &DatabaseTransaction,
        step: &WorkflowStep,
    ) -> WorkflowResult<bool> {
        let now = Utc::now().fixed_offset();
        let id = self.progress.phase.receipt().unwrap_or_else(Uuid::new_v4);
        self.progress.attempts += 1;
        let deadline = step.timeout_ms.map(|ms| now + Duration::milliseconds(ms));
        let (phase, due) = match step.step_type {
            StepType::Delay => {
                let delay = now + Duration::milliseconds(delay_ms(step)?);
                (
                    Phase::Timer(id),
                    Some(deadline.map_or(delay, |end| end.min(delay))),
                )
            }
            StepType::WaitForSignal => (Phase::Signal(id), deadline),
            // Allow the live executor's deadline and a grace period to settle
            // its result. Recovery only replays demonstrably pure operations.
            _ => (
                Phase::Running(id),
                Some(deadline.unwrap_or(now + Duration::hours(1)) + Duration::seconds(10)),
            ),
        };
        let dispatch = matches!(phase, Phase::Running(_));
        let status = if dispatch {
            StepExecutionStatus::Running
        } else {
            StepExecutionStatus::Pending
        };
        if matches!(self.progress.phase, Phase::Ready) {
            receipt::ActiveModel {
                id: Set(id),
                execution_id: Set(self.id),
                step_id: Set(step.id),
                status: Set(status),
                input: Set(self.context.clone()),
                output: Set(Value::Null),
                error: Set(None),
                started_at: Set(now),
                completed_at: Set(None),
            }
            .insert(tx)
            .await?;
        } else {
            update_receipt(tx, self.id, id, status, Value::Null, None).await?;
        }
        self.progress.phase = phase;
        self.progress.deferred_wait_deadline = None;
        self.due_at = due;
        Ok(dispatch)
    }

    fn finish(&mut self) {
        if let Some(c) = &self.progress.compensating {
            self.status = c.status;
            self.error = Some(c.reason.clone());
        } else {
            self.status = ExecutionStatus::Completed;
        }
    }

    fn next(&mut self) {
        self.progress.position += 1;
        self.progress.attempts = 0;
        self.progress.phase = Phase::Ready;
        self.progress.deferred_wait_deadline = None;
        self.due_at = Some(Utc::now().fixed_offset());
        if self.is_done() {
            self.finish();
        }
    }

    fn abort(&mut self, status: ExecutionStatus, reason: String) -> WorkflowResult<()> {
        if self.progress.compensating.is_some() {
            self.status = ExecutionStatus::ReconciliationRequired;
            self.error = Some(format!("compensation failed: {reason}"));
            return Ok(());
        }
        if self.plan.native_digest.is_some() {
            let confirmed = self
                .progress
                .confirmed
                .iter()
                .map(|index| {
                    self.plan
                        .steps
                        .get(*index)
                        .cloned()
                        .ok_or(WorkflowError::ExecutionOutcomeUncertain(self.id))
                })
                .collect::<WorkflowResult<Vec<_>>>()?;
            let steps = super::process::compensation_plan(&confirmed)?;
            if !steps.is_empty() {
                self.progress.compensating = Some(Compensation {
                    status,
                    reason,
                    steps,
                });
                self.progress.position = 0;
                self.progress.attempts = 0;
                self.progress.phase = Phase::Ready;
                self.progress.deferred_wait_deadline = None;
                self.due_at = Some(Utc::now().fixed_offset());
                return Ok(());
            }
        }
        self.status = status;
        self.error = Some(reason);
        Ok(())
    }

    async fn complete(
        &mut self,
        tx: &DatabaseTransaction,
        step: &WorkflowStep,
        result: WorkflowResult<StepOutput>,
    ) -> WorkflowResult<()> {
        let id = self
            .progress
            .phase
            .receipt()
            .ok_or(WorkflowError::ExecutionOutcomeUncertain(self.id))?;
        match result {
            Ok(output) => {
                if step.step_type != StepType::EmitEvent {
                    update_receipt(
                        tx,
                        self.id,
                        id,
                        StepExecutionStatus::Completed,
                        output.data,
                        None,
                    )
                    .await?;
                }
                self.context = output.context.data;
                if self.progress.compensating.is_none() {
                    self.progress.confirmed.push(self.progress.position);
                }
                self.next();
                if !output.should_continue && self.progress.compensating.is_none() {
                    self.finish();
                }
            }
            Err(error) => {
                let reason = error.to_string();
                let timed_out = matches!(error, WorkflowError::StepTimedOut { .. });
                let unavailable = matches!(
                    error,
                    WorkflowError::UnknownStepType(_) | WorkflowError::NotActive(_)
                );
                let uncertain = matches!(error, WorkflowError::ExecutionOutcomeUncertain(_))
                    || (potentially_external_step(&step.step_type) && !unavailable)
                    || (step.step_type == StepType::Activity
                        && !unavailable
                        && !matches!(
                            error,
                            WorkflowError::StepFailed(_) | WorkflowError::InvalidStepConfig(_)
                        ));
                if uncertain {
                    update_receipt(
                        tx,
                        self.id,
                        id,
                        StepExecutionStatus::ReconciliationRequired,
                        Value::Null,
                        Some(reason.clone()),
                    )
                    .await?;
                    self.status = ExecutionStatus::ReconciliationRequired;
                    self.error = Some(reason);
                    return Ok(());
                }
                let (max_retries, base) = retry_policy(step)?;
                let safe = !unavailable
                    && step.step_type != StepType::Activity
                    && !potentially_external_step(&step.step_type);
                if safe && self.progress.attempts <= max_retries {
                    let delay = base
                        .saturating_mul(1 << (self.progress.attempts - 1))
                        .min(300_000);
                    update_receipt(
                        tx,
                        self.id,
                        id,
                        StepExecutionStatus::Pending,
                        Value::Null,
                        Some(reason),
                    )
                    .await?;
                    self.progress.phase = Phase::Retry(id);
                    self.progress.deferred_wait_deadline = None;
                    self.due_at =
                        Some(Utc::now().fixed_offset() + Duration::milliseconds(delay as i64));
                } else if safe && step.on_error == OnError::Skip {
                    update_receipt(
                        tx,
                        self.id,
                        id,
                        StepExecutionStatus::Skipped,
                        Value::Null,
                        Some(reason),
                    )
                    .await?;
                    self.next();
                } else {
                    update_receipt(
                        tx,
                        self.id,
                        id,
                        StepExecutionStatus::Failed,
                        Value::Null,
                        Some(reason.clone()),
                    )
                    .await?;
                    self.abort(
                        if timed_out {
                            ExecutionStatus::TimedOut
                        } else {
                            ExecutionStatus::Failed
                        },
                        reason,
                    )?;
                }
            }
        }
        Ok(())
    }
}

async fn update_receipt(
    tx: &DatabaseTransaction,
    execution_id: Uuid,
    id: Uuid,
    status: StepExecutionStatus,
    output: Value,
    error: Option<String>,
) -> WorkflowResult<()> {
    use receipt::Column;
    let completed_at = (!matches!(
        status,
        StepExecutionStatus::Pending | StepExecutionStatus::Running
    ))
    .then(|| Utc::now().fixed_offset());
    let changed = receipt::Entity::update_many()
        .col_expr(Column::Status, Expr::value(status.to_string()))
        .col_expr(Column::Output, Expr::value(output))
        .col_expr(Column::Error, Expr::value(error))
        .col_expr(Column::CompletedAt, Expr::value(completed_at))
        .filter(Column::ExecutionId.eq(execution_id))
        .filter(Column::Id.eq(id))
        .filter(Column::Status.is_in([
            StepExecutionStatus::Running.to_string(),
            StepExecutionStatus::Pending.to_string(),
        ]))
        .exec(tx)
        .await?
        .rows_affected;
    if changed != 1 {
        return Err(WorkflowError::ExecutionOutcomeUncertain(execution_id));
    }
    Ok(())
}

#[cfg(test)]
#[path = "continuation_tests.rs"]
mod tests;
