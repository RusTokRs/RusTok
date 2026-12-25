use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use rustok_core::events::{ContractEventWriteOnceError, TransactionalEventBus};
use rustok_events::{ContractEventEnvelope, WorkflowSignalEvent};
use sea_orm::sea_query::Expr;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, DatabaseTransaction, EntityTrait,
    QueryFilter, Set, TransactionTrait,
};
use serde_json::Value;
use tracing::{error, info, instrument, warn};
use uuid::Uuid;

use crate::entities::{
    ExecutionStatus, OnError, StepExecutionStatus, StepType, WorkflowStepExecutionActiveModel,
    workflow_cron_firing, workflow_execution, workflow_step_execution,
};
use crate::error::{WorkflowError, WorkflowResult};
use crate::steps::{DelayStep, EmitEventStep, StepContext, StepOutput, WorkflowStep};

/// A configured step timeout is an actual deadline, not stored-only
/// metadata. Very large or nonpositive durations are rejected explicitly.
const MAX_STEP_TIMEOUT_MS: i64 = 3_600_000;

pub(crate) fn validate_step_timeout_ms(timeout_ms: Option<i64>) -> WorkflowResult<()> {
    if let Some(ms) = timeout_ms
        && !(1..=MAX_STEP_TIMEOUT_MS).contains(&ms)
    {
        return Err(crate::error::WorkflowError::InvalidStepConfig(format!(
            "timeout_ms must be between 1 and {MAX_STEP_TIMEOUT_MS}"
        )));
    }
    Ok(())
}

async fn execute_with_step_timeout(
    executor: &dyn WorkflowStep,
    step: &crate::entities::WorkflowStep,
    context: StepContext,
) -> WorkflowResult<StepOutput> {
    validate_step_timeout_ms(step.timeout_ms)?;
    if let Some(timeout_ms) = step.timeout_ms {
        tokio::time::timeout(
            tokio::time::Duration::from_millis(timeout_ms as u64),
            executor.execute(&step.config, context),
        )
        .await
        .map_err(|_| crate::error::WorkflowError::StepTimedOut {
            step_id: step.id,
            timeout_ms: timeout_ms as u64,
        })?
    } else {
        executor.execute(&step.config, context).await
    }
}

/// External or script steps do not support blind retries. Their owners need
/// an idempotency receipt or explicit reconciliation before re-dispatch.
pub(super) fn potentially_external_step(step_type: &StepType) -> bool {
    matches!(
        step_type,
        StepType::Http | StepType::Notify | StepType::AlloyScript
    )
}

/// Registry of available step executors, keyed by step type string.
type StepRegistry = HashMap<String, Arc<dyn WorkflowStep>>;

fn default_registry() -> StepRegistry {
    let mut map: StepRegistry = HashMap::new();
    map.insert("emit_event".into(), Arc::new(EmitEventStep));
    map.insert("delay".into(), Arc::new(DelayStep));
    map
}

/// Executes workflow step chains linearly, persisting execution logs.
#[derive(Clone)]
pub struct WorkflowEngine {
    pub(crate) policy: Option<rustok_api::module_policy::SharedModuleEffectivePolicyReader>,
    pub(super) author: Option<rustok_workflow_ports::ScenarioAuthor>,
    pub(super) db: DatabaseConnection,
    pub(super) activities: super::process::ActivityRegistry,
    pub(super) steps: StepRegistry,
    events: Option<TransactionalEventBus>,
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct WorkflowEventOrigin {
    pub actor_id: Option<Uuid>,
    pub causation_id: Option<Uuid>,
    pub workflow_chain: Vec<Uuid>,
}

/// A scenario trigger authorizes one observed definition revision. A manual
/// force request may bypass status, never a changed definition or credentials.
#[derive(Clone, Copy, Default)]
pub(super) struct ScenarioAdmission {
    pub(super) revision: Option<chrono::DateTime<chrono::FixedOffset>>,
    pub(super) force: bool,
}

impl ScenarioAdmission {
    pub(super) fn selected(definition: &crate::entities::Workflow, force: bool) -> Self {
        Self {
            revision: Some(definition.updated_at),
            force,
        }
    }
}

pub(super) struct StepAttempt<'a> {
    pub(super) execution_id: Uuid,
    pub(super) step_execution_id: Uuid,
    pub(super) cron_fence: Option<(Uuid, Uuid)>,
    pub(super) origin: &'a WorkflowEventOrigin,
}

pub(crate) async fn modules_enabled(
    db: &DatabaseConnection,
    reader: Option<&rustok_api::module_policy::SharedModuleEffectivePolicyReader>,
    tenant: Uuid,
    slugs: &[&str],
) -> WorkflowResult<bool> {
    if let Some(reader) = reader {
        let snapshot = reader
            .0
            .resolve(tenant)
            .await
            .map_err(|_| WorkflowError::NotActive("Tenant policy unavailable".into()))?;
        return Ok(slugs.iter().all(|slug| {
            snapshot
                .decisions
                .iter()
                .any(|d| d.module_slug == *slug && d.enabled)
        }));
    }
    // Detached engines can check explicit tenant intent only.
    for slug in slugs {
        if !rustok_api::is_tenant_module_enabled(db, tenant, slug).await? {
            return Ok(false);
        }
    }
    Ok(true)
}

impl WorkflowEngine {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            steps: default_registry(),
            author: None,
            policy: None,
            activities: Default::default(),
            events: None,
        }
    }

    pub fn with_extensions(mut self, extensions: &rustok_core::ModuleRuntimeExtensions) -> Self {
        self.policy = extensions.get().cloned();
        self.author = extensions
            .get::<rustok_workflow_ports::ScenarioAuthor>()
            .copied();
        if let Some(registry) = extensions.get::<super::process::ActivityRegistry>() {
            self.activities = registry.clone();
        }
        if let Some(providers) = extensions.get::<rustok_workflow_ports::StepProviders>() {
            for (owner, step) in providers.entries() {
                self.steps.insert(
                    step.step_type().into(),
                    Arc::new(crate::scenario::BoundStep {
                        db: self.db.clone(),
                        owner,
                        policy: self.policy.clone(),
                        step,
                    }),
                );
            }
        }
        self
    }

    pub(crate) async fn author_enabled(&self, tenant: Uuid) -> WorkflowResult<bool> {
        let Some(author) = self.author else {
            return Ok(false);
        };
        self.modules_enabled(tenant, &["workflow", author.slug()])
            .await
    }

    pub(crate) async fn modules_enabled(
        &self,
        tenant: Uuid,
        slugs: &[&str],
    ) -> WorkflowResult<bool> {
        modules_enabled(&self.db, self.policy.as_ref(), tenant, slugs).await
    }

    pub fn with_event_bus(mut self, events: Option<TransactionalEventBus>) -> Self {
        self.events = events;
        self
    }

    pub fn register_step<S: WorkflowStep + 'static>(&mut self, step: S) {
        self.steps.insert(step.step_type().into(), Arc::new(step));
    }

    /// Validate static scenario configuration at authoring time. Detached
    /// legacy callers without a registered author can still inspect or repair
    /// old data; actual execution always requires a bound provider.
    pub(crate) fn validate_scenario_provider(
        &self,
        step: &crate::entities::WorkflowStep,
    ) -> WorkflowResult<()> {
        if matches!(step.step_type, StepType::Delay | StepType::WaitForSignal) {
            return Ok(());
        }
        match self.steps.get(&step.step_type.to_string()) {
            Some(executor) => executor.validate_config(&step.config),
            None if self.author.is_none() => Ok(()),
            None => Err(WorkflowError::UnknownStepType(step.step_type.to_string())),
        }
    }

    pub(crate) async fn validate_provider_admission(
        &self,
        step: &crate::entities::WorkflowStep,
        tenant: Uuid,
    ) -> WorkflowResult<()> {
        if matches!(
            step.step_type,
            StepType::Activity | StepType::WaitForSignal | StepType::Delay
        ) {
            return Ok(());
        }
        let executor = self
            .steps
            .get(&step.step_type.to_string())
            .ok_or_else(|| WorkflowError::UnknownStepType(step.step_type.to_string()))?;
        executor.validate_config(&step.config)?;
        executor.validate_admission(&step.config, tenant).await
    }

    /// Execute a workflow given its steps and an initial context derived from the trigger event.
    #[instrument(skip(self, steps, initial_context), fields(workflow_id = %workflow_id))]
    pub async fn execute(
        &self,
        workflow_id: Uuid,
        tenant_id: Uuid,
        trigger_event_id: Option<Uuid>,
        steps: Vec<crate::entities::WorkflowStep>,
        initial_context: Value,
    ) -> WorkflowResult<Uuid> {
        self.execute_with_origin(
            workflow_id,
            tenant_id,
            trigger_event_id,
            steps,
            initial_context,
            WorkflowEventOrigin::default(),
            ScenarioAdmission::default(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn execute_with_origin(
        &self,
        workflow_id: Uuid,
        tenant_id: Uuid,
        trigger_event_id: Option<Uuid>,
        steps: Vec<crate::entities::WorkflowStep>,
        initial_context: Value,
        origin: WorkflowEventOrigin,
        admission: ScenarioAdmission,
    ) -> WorkflowResult<Uuid> {
        self.admit(
            workflow_id,
            tenant_id,
            trigger_event_id,
            steps,
            initial_context,
            origin,
            false,
            admission,
        )
        .await
    }

    /// The Workflow cron owner inserts a trigger journal and checks its firing
    /// attempt inside one DB transaction before calling this method. Never
    /// insert another execution row or bypass that reservation here.
    #[instrument(skip(self, steps, initial_context), fields(execution_id = %execution_id, firing_id = %firing_id))]
    pub(crate) async fn execute_preclaimed_cron(
        &self,
        execution_id: Uuid,
        firing_id: Uuid,
        attempt_token: Uuid,
        steps: Vec<crate::entities::WorkflowStep>,
        initial_context: Value,
    ) -> WorkflowResult<Uuid> {
        self.run_recorded_execution(
            execution_id,
            steps,
            initial_context,
            Some((firing_id, attempt_token)),
            &WorkflowEventOrigin::default(),
        )
        .await
    }

    async fn run_recorded_execution(
        &self,
        execution_id: Uuid,
        steps: Vec<crate::entities::WorkflowStep>,
        initial_context: Value,
        cron_fence: Option<(Uuid, Uuid)>,
        origin: &WorkflowEventOrigin,
    ) -> WorkflowResult<Uuid> {
        info!(
            execution_id = %execution_id,
            steps = steps.len(),
            "Starting workflow execution"
        );

        let tenant_id = workflow_execution::Entity::find_by_id(execution_id)
            .one(&self.db)
            .await?
            .ok_or(WorkflowError::ExecutionNotFound(execution_id))?
            .tenant_id;
        let mut context = StepContext::new(initial_context);
        // A cron lease cannot be handed off to a non-cron continuation.
        // Refuse the entire plan before any side effects.
        let cron_trigger = serde_json::json!({"type": "cron"});
        let mut admission_failed = false;
        let mut positions = std::collections::HashSet::new();
        for step in &steps {
            if !positions.insert(step.position)
                || super::workflow_service::validate_scenario_step(&cron_trigger, step).is_err()
                || validate_step_timeout_ms(step.timeout_ms).is_err()
                || !self.steps.contains_key(&step.step_type.to_string())
                || self
                    .validate_provider_admission(step, tenant_id)
                    .await
                    .is_err()
            {
                admission_failed = true;
                break;
            }
        }
        if admission_failed {
            if let Some((firing_id, token)) = cron_fence {
                self.finish_claimed_cron_execution(
                    execution_id,
                    firing_id,
                    token,
                    ExecutionStatus::Failed,
                    context.data,
                    Some("Cron plan has invalid, unavailable or non-inline steps".into()),
                )
                .await?;
            }
            return Ok(execution_id);
        }
        let mut failed = false;
        let mut timed_out = false;
        let mut failure_msg = String::new();

        'steps: for step in &steps {
            // Another process can classify an expired attempt for review,
            // but cannot authorize this stale owner to issue another effect.
            // Check the DB fence before every next step, not only when the
            // execution is first journaled.
            if let Some((firing_id, token)) = cron_fence {
                self.assert_cron_attempt(execution_id, firing_id, token)
                    .await?;
            }
            context.tenant_id = Some(tenant_id);
            context.actor_id = origin.actor_id;
            context.effect_key = Some(super::continuation::effect_key(
                tenant_id,
                execution_id,
                step.id,
            ));
            let step_execution_id = Uuid::new_v4();
            let attempt = StepAttempt {
                execution_id,
                step_execution_id,
                cron_fence,
                origin,
            };
            let step_input = context.data.clone();

            // Record step as running
            let step_exec = WorkflowStepExecutionActiveModel {
                id: Set(step_execution_id),
                execution_id: Set(execution_id),
                step_id: Set(step.id),
                status: Set(StepExecutionStatus::Running),
                input: Set(step_input.clone()),
                output: Set(Value::Null),
                error: Set(None),
                started_at: Set(Utc::now().fixed_offset()),
                completed_at: Set(None),
            };
            step_exec.insert(&self.db).await?;

            let step_type_str = step.step_type.to_string();
            let executor = match self.steps.get(&step_type_str) {
                Some(e) => e.clone(),
                None => {
                    warn!(step_type = %step_type_str, "No executor registered for step type");
                    self.finish_step_execution(
                        step_execution_id,
                        StepExecutionStatus::Failed,
                        step_input,
                        Value::Null,
                        Some(format!("Unknown step type: {step_type_str}")),
                    )
                    .await?;

                    failed = true;
                    failure_msg = format!("Unknown step type: {step_type_str}");
                    break 'steps;
                }
            };

            if let Some((firing_id, token)) = cron_fence
                && !self
                    .cron_dispatch_allowed(tenant_id, execution_id, firing_id, token)
                    .await?
            {
                failed = true;
                failure_msg = "Scenario author authority unavailable before dispatch".into();
                self.finish_step_execution(
                    step_execution_id,
                    StepExecutionStatus::Failed,
                    step_input,
                    Value::Null,
                    Some(failure_msg.clone()),
                )
                .await?;
                break 'steps;
            }

            let result = self
                .execute_step(executor.as_ref(), step, context.clone(), &attempt)
                .await;

            match result {
                Ok(output) => {
                    if step.step_type != StepType::EmitEvent {
                        self.finish_step_execution(
                            step_execution_id,
                            StepExecutionStatus::Completed,
                            step_input,
                            output.data.clone(),
                            None,
                        )
                        .await?;
                    }

                    context = output.context;

                    if !output.should_continue {
                        info!(step_id = %step.id, "Step signalled stop — halting execution");
                        break 'steps;
                    }
                }
                Err(err) => {
                    if step.step_type == StepType::EmitEvent
                        && matches!(
                            err,
                            WorkflowError::ExecutionOutcomeUncertain(_)
                                | WorkflowError::CronReconciliationConflict(_)
                        )
                    {
                        return Err(err);
                    }
                    let err_msg = err.to_string();
                    let step_timed_out =
                        matches!(err, crate::error::WorkflowError::StepTimedOut { .. });
                    error!(step_id = %step.id, error = %err_msg, "Step failed");

                    let external_outcome_uncertain = potentially_external_step(&step.step_type);
                    self.finish_step_execution(
                        step_execution_id,
                        if external_outcome_uncertain {
                            StepExecutionStatus::ReconciliationRequired
                        } else {
                            StepExecutionStatus::Failed
                        },
                        step_input.clone(),
                        Value::Null,
                        Some(err_msg.clone()),
                    )
                    .await?;

                    // These steps may have issued a non-transactional effect
                    // before receiving a timeout or a lost response. Neither
                    // on_error=retry nor on_error=skip can prove it is safe to
                    // send again or ignore the result. Preserve uncertainty
                    // for an operator instead of claiming a terminal failure.
                    // An error variant does not prove where the external
                    // effect stopped. Even a misclassified validation error
                    // from a pluggable executor may follow a remote send.
                    if external_outcome_uncertain {
                        let uncertain_reason = Some(format!(
                            "step {} has an unconfirmed external outcome",
                            step.id
                        ));
                        if let Some((firing_id, token)) = cron_fence {
                            self.finish_claimed_cron_execution(
                                execution_id,
                                firing_id,
                                token,
                                ExecutionStatus::ReconciliationRequired,
                                context.data,
                                uncertain_reason,
                            )
                            .await?;
                        } else {
                            self.finish_execution(
                                execution_id,
                                ExecutionStatus::ReconciliationRequired,
                                context.data,
                                uncertain_reason,
                            )
                            .await?;
                        }
                        return Err(crate::error::WorkflowError::ExecutionOutcomeUncertain(
                            execution_id,
                        ));
                    }

                    match step.on_error {
                        OnError::Stop => {
                            failed = true;
                            timed_out = step_timed_out;
                            failure_msg = err_msg;
                            break 'steps;
                        }
                        OnError::Skip => {
                            // Update step status to skipped and continue
                            self.update_step_status(
                                step_execution_id,
                                StepExecutionStatus::Skipped,
                            )
                            .await?;
                            continue 'steps;
                        }
                        OnError::Retry => {
                            // Same declared bounds as durable continuations.
                            let (max_retries, retry_base_ms) =
                                super::continuation::retry_policy(step)?;

                            let mut last_err = err_msg.clone();
                            let mut last_timed_out = step_timed_out;
                            let mut succeeded = false;
                            let mut stop_after_success = false;

                            for retry_index in 1..=max_retries {
                                let multiplier = 2u64
                                    .checked_pow(retry_index.saturating_sub(1))
                                    .unwrap_or(u64::MAX);
                                let backoff = retry_base_ms.saturating_mul(multiplier).min(300_000);
                                warn!(
                                    step_id = %step.id,
                                    attempt = retry_index,
                                    backoff_ms = backoff,
                                    "Retrying step after failure"
                                );
                                tokio::time::sleep(tokio::time::Duration::from_millis(backoff))
                                    .await;

                                // The original attempt may have been fenced
                                // or its author withdrawn during backoff.
                                if let Some((firing_id, token)) = cron_fence
                                    && !self
                                        .cron_dispatch_allowed(
                                            tenant_id,
                                            execution_id,
                                            firing_id,
                                            token,
                                        )
                                        .await?
                                {
                                    last_err =
                                        "Scenario author authority unavailable before retry".into();
                                    last_timed_out = false;
                                    break;
                                }

                                match self
                                    .execute_step(
                                        executor.as_ref(),
                                        step,
                                        context.clone(),
                                        &attempt,
                                    )
                                    .await
                                {
                                    Ok(out) => {
                                        stop_after_success = !out.should_continue;
                                        if step.step_type != StepType::EmitEvent {
                                            self.finish_step_execution(
                                                step_execution_id,
                                                StepExecutionStatus::Completed,
                                                step_input.clone(),
                                                out.data,
                                                None,
                                            )
                                            .await?;
                                        }
                                        context = out.context;
                                        succeeded = true;
                                        break;
                                    }
                                    Err(retry_err) => {
                                        if step.step_type == StepType::EmitEvent
                                            && matches!(
                                                retry_err,
                                                WorkflowError::ExecutionOutcomeUncertain(_)
                                                    | WorkflowError::CronReconciliationConflict(_)
                                            )
                                        {
                                            return Err(retry_err);
                                        }
                                        last_timed_out = matches!(
                                            retry_err,
                                            crate::error::WorkflowError::StepTimedOut { .. }
                                        );
                                        last_err = retry_err.to_string();
                                    }
                                }
                            }

                            if succeeded && stop_after_success {
                                // The same stop signal must be honored on
                                // first attempt and after a successful retry.
                                break 'steps;
                            }
                            if !succeeded {
                                failed = true;
                                timed_out = last_timed_out;
                                failure_msg = last_err.clone();
                                self.finish_step_execution(
                                    step_execution_id,
                                    StepExecutionStatus::Failed,
                                    step_input,
                                    Value::Null,
                                    Some(failure_msg.clone()),
                                )
                                .await?;
                                break 'steps;
                            }
                        }
                    }
                }
            }
        }

        // A superseded attempt must not publish a terminal execution state.
        // Its earlier external effects need reconciliation; a stale worker
        // cannot certify completion after the operator has changed the fence.
        if let Some((firing_id, token)) = cron_fence {
            self.assert_cron_attempt(execution_id, firing_id, token)
                .await?;
        }

        // Finalize execution
        let final_status = if failed && timed_out {
            ExecutionStatus::TimedOut
        } else if failed {
            ExecutionStatus::Failed
        } else {
            ExecutionStatus::Completed
        };

        let last_error = if failed { Some(failure_msg) } else { None };
        if let Some((firing_id, token)) = cron_fence {
            self.finish_claimed_cron_execution(
                execution_id,
                firing_id,
                token,
                final_status,
                context.data,
                last_error,
            )
            .await?;
        } else {
            self.finish_execution(execution_id, final_status, context.data, last_error)
                .await?;
        }

        info!(execution_id = %execution_id, success = !failed, "Workflow execution finished");

        Ok(execution_id)
    }

    pub(super) async fn execute_step(
        &self,
        executor: &dyn WorkflowStep,
        step: &crate::entities::WorkflowStep,
        context: StepContext,
        attempt: &StepAttempt<'_>,
    ) -> WorkflowResult<StepOutput> {
        if step.step_type != StepType::EmitEvent {
            return execute_with_step_timeout(executor, step, context).await;
        }
        validate_step_timeout_ms(step.timeout_ms)?;
        let publication = async {
            let output = executor.execute(&step.config, context).await?;
            self.publish_signal(step, output, attempt).await
        };
        match step.timeout_ms {
            Some(ms) => {
                tokio::time::timeout(std::time::Duration::from_millis(ms as u64), publication)
                    .await
                    .map_err(|_| WorkflowError::ExecutionOutcomeUncertain(attempt.execution_id))?
            }
            None => publication.await,
        }
    }

    async fn publish_signal(
        &self,
        step: &crate::entities::WorkflowStep,
        mut output: StepOutput,
        attempt: &StepAttempt<'_>,
    ) -> WorkflowResult<StepOutput> {
        let events = self.events.as_ref().ok_or_else(|| {
            WorkflowError::StepFailed("Workflow Events publisher is unavailable".into())
        })?;
        let signal = crate::steps::emit_event::signal_name(&step.config)?;
        let mut workflow_chain = attempt.origin.workflow_chain.clone();
        workflow_chain.push(step.workflow_id);
        let event = WorkflowSignalEvent {
            execution_id: attempt.execution_id,
            step_id: step.id,
            signal: signal.to_owned(),
            workflow_chain,
        };
        let event_id = attempt.step_execution_id;
        let transaction = self.db.begin().await?;
        let result = async {
            if let Some((firing_id, token)) = attempt.cron_fence {
                Self::lock_cron_attempt(&transaction, attempt.execution_id, firing_id, token)
                    .await?;
            }
            let execution = workflow_execution::Entity::find_by_id(attempt.execution_id)
                .filter(workflow_execution::Column::WorkflowId.eq(step.workflow_id))
                .filter(workflow_execution::Column::Status.eq(ExecutionStatus::Running.to_string()))
                .one(&transaction)
                .await?
                .ok_or(WorkflowError::ExecutionOutcomeUncertain(
                    attempt.execution_id,
                ))?;
            let envelope = match attempt.origin.causation_id {
                Some(cause) => ContractEventEnvelope::new_with_envelope_id_and_causation(
                    event_id,
                    execution.tenant_id,
                    attempt.origin.actor_id,
                    cause,
                    event,
                ),
                None => ContractEventEnvelope::new_with_envelope_id(
                    event_id,
                    execution.tenant_id,
                    attempt.origin.actor_id,
                    event,
                ),
            }
            .map_err(|error| WorkflowError::InvalidStepConfig(error.to_string()))?;
            output.data = serde_json::json!({
                "event_type": signal,
                "event_id": event_id,
                "status": "emitted",
            });
            use crate::entities::workflow_step_execution::Column;
            let completed = workflow_step_execution::Entity::update_many()
                .col_expr(
                    Column::Status,
                    Expr::value(StepExecutionStatus::Completed.to_string()),
                )
                .col_expr(Column::Output, Expr::value(output.data.clone()))
                .col_expr(Column::Error, Expr::value(Option::<String>::None))
                .col_expr(Column::CompletedAt, Expr::value(Utc::now().fixed_offset()))
                .filter(Column::Id.eq(event_id))
                .filter(Column::ExecutionId.eq(attempt.execution_id))
                .filter(Column::StepId.eq(step.id))
                .filter(Column::Status.is_in([
                    StepExecutionStatus::Running.to_string(),
                    StepExecutionStatus::Failed.to_string(),
                ]))
                .exec(&transaction)
                .await?
                .rows_affected;
            if completed != 1 {
                return Err(WorkflowError::ExecutionOutcomeUncertain(
                    attempt.execution_id,
                ));
            }
            match events
                .publish_contract_once_in_tx(&transaction, envelope)
                .await
            {
                Ok(written_id) if written_id == event_id => Ok(()),
                Err(ContractEventWriteOnceError::Unavailable) => Err(WorkflowError::StepFailed(
                    "Workflow signal publication failed".into(),
                )),
                Ok(_) | Err(ContractEventWriteOnceError::Conflict) => Err(
                    WorkflowError::ExecutionOutcomeUncertain(attempt.execution_id),
                ),
            }
        }
        .await;
        if let Err(error) = result {
            transaction
                .rollback()
                .await
                .map_err(|_| WorkflowError::ExecutionOutcomeUncertain(attempt.execution_id))?;
            return Err(error);
        }
        transaction
            .commit()
            .await
            .map_err(|_| WorkflowError::ExecutionOutcomeUncertain(attempt.execution_id))?;
        Ok(output)
    }

    /// Check current policy before a new effect; retain the distinction from
    /// the firing fence, which must also be checked at terminal settlement.
    /// Policy failure before dispatch is a known refusal, not an ambiguous
    /// external outcome. The already admitted journal can close safely.
    async fn cron_dispatch_allowed(
        &self,
        tenant_id: Uuid,
        execution_id: Uuid,
        firing_id: Uuid,
        token: Uuid,
    ) -> WorkflowResult<bool> {
        let allowed = match self.author_enabled(tenant_id).await {
            Ok(enabled) => enabled,
            Err(error) => {
                warn!(%tenant_id, %error, "Cron author policy unavailable before dispatch");
                false
            }
        };
        self.assert_cron_attempt(execution_id, firing_id, token)
            .await?;
        Ok(allowed)
    }

    async fn assert_cron_attempt(
        &self,
        execution_id: Uuid,
        firing_id: Uuid,
        token: Uuid,
    ) -> WorkflowResult<()> {
        let owned = workflow_cron_firing::Entity::find_by_id(firing_id)
            .filter(workflow_cron_firing::Column::ExecutionId.eq(execution_id))
            .filter(workflow_cron_firing::Column::Status.eq(workflow_cron_firing::RUNNING))
            .filter(workflow_cron_firing::Column::AttemptToken.eq(token))
            .one(&self.db)
            .await?
            .is_some();
        if !owned {
            return Err(crate::error::WorkflowError::CronReconciliationConflict(
                firing_id,
            ));
        }
        Ok(())
    }

    async fn finish_step_execution(
        &self,
        id: Uuid,
        status: StepExecutionStatus,
        _input: Value,
        output: Value,
        error: Option<String>,
    ) -> WorkflowResult<()> {
        use crate::entities::workflow_step_execution::Column;

        workflow_step_execution::Entity::update_many()
            .col_expr(
                workflow_step_execution::Column::Status,
                Expr::value(status.to_string()),
            )
            .col_expr(workflow_step_execution::Column::Output, Expr::value(output))
            .col_expr(workflow_step_execution::Column::Error, Expr::value(error))
            .col_expr(
                workflow_step_execution::Column::CompletedAt,
                Expr::value(Utc::now().fixed_offset()),
            )
            .filter(Column::Id.eq(id))
            .exec(&self.db)
            .await?;

        Ok(())
    }

    async fn update_step_status(
        &self,
        id: Uuid,
        status: StepExecutionStatus,
    ) -> WorkflowResult<()> {
        use crate::entities::workflow_step_execution::Column;

        workflow_step_execution::Entity::update_many()
            .col_expr(
                workflow_step_execution::Column::Status,
                Expr::value(status.to_string()),
            )
            .filter(Column::Id.eq(id))
            .exec(&self.db)
            .await?;

        Ok(())
    }

    /// The current cron attempt owns terminal writes only while its firing
    /// token is still current. Lock that row and update the execution journal
    /// in the same transaction so an operator decision cannot be overwritten
    /// between a separate check and the final DB status write.
    async fn finish_claimed_cron_execution(
        &self,
        execution_id: Uuid,
        firing_id: Uuid,
        token: Uuid,
        status: ExecutionStatus,
        context: Value,
        error: Option<String>,
    ) -> WorkflowResult<()> {
        let transaction = self.db.begin().await?;
        Self::lock_cron_attempt(&transaction, execution_id, firing_id, token).await?;
        let completed = workflow_execution::Entity::update_many()
            .col_expr(
                workflow_execution::Column::Status,
                Expr::value(status.to_string()),
            )
            .col_expr(workflow_execution::Column::Context, Expr::value(context))
            .col_expr(workflow_execution::Column::Error, Expr::value(error))
            .col_expr(
                workflow_execution::Column::CompletedAt,
                Expr::value(Utc::now().fixed_offset()),
            )
            .filter(workflow_execution::Column::Id.eq(execution_id))
            .filter(workflow_execution::Column::TriggerEventId.eq(firing_id))
            .filter(workflow_execution::Column::Status.eq(ExecutionStatus::Running.to_string()))
            .exec(&transaction)
            .await?
            .rows_affected;
        if completed != 1 {
            return Err(WorkflowError::CronReconciliationConflict(firing_id));
        }
        transaction.commit().await?;
        Ok(())
    }

    async fn lock_cron_attempt(
        transaction: &DatabaseTransaction,
        execution_id: Uuid,
        firing_id: Uuid,
        token: Uuid,
    ) -> WorkflowResult<()> {
        let owns = workflow_cron_firing::Entity::update_many()
            .col_expr(
                workflow_cron_firing::Column::ClaimedAt,
                Expr::value(Utc::now().fixed_offset()),
            )
            .filter(workflow_cron_firing::Column::Id.eq(firing_id))
            .filter(workflow_cron_firing::Column::Status.eq(workflow_cron_firing::RUNNING))
            .filter(workflow_cron_firing::Column::AttemptToken.eq(token))
            .filter(workflow_cron_firing::Column::ExecutionId.eq(execution_id))
            .exec(transaction)
            .await?
            .rows_affected;
        if owns != 1 {
            return Err(crate::error::WorkflowError::CronReconciliationConflict(
                firing_id,
            ));
        }
        Ok(())
    }

    async fn finish_execution(
        &self,
        id: Uuid,
        status: ExecutionStatus,
        context: Value,
        error: Option<String>,
    ) -> WorkflowResult<()> {
        use crate::entities::workflow_execution::Column;

        workflow_execution::Entity::update_many()
            .col_expr(
                workflow_execution::Column::Status,
                Expr::value(status.to_string()),
            )
            .col_expr(workflow_execution::Column::Context, Expr::value(context))
            .col_expr(workflow_execution::Column::Error, Expr::value(error))
            .col_expr(
                workflow_execution::Column::CompletedAt,
                Expr::value(Utc::now().fixed_offset()),
            )
            .filter(Column::Id.eq(id))
            .exec(&self.db)
            .await?;

        Ok(())
    }
}

#[cfg(test)]
mod durable_external_step_tests {
    use super::*;
    use crate::entities::{WorkflowStatus, workflow, workflow_step};
    use crate::error::WorkflowError;
    use crate::steps::{StepOutput, WorkflowStep};
    use rustok_core::events::{EventEnvelope, EventHandler, EventTransport, ReliabilityLevel};
    use rustok_events::ContractEventPayload;
    use sea_orm::{ConnectionTrait, DbBackend, Statement};
    use sea_orm::{Database, EntityTrait};
    use sea_orm_migration::SchemaManager;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct SignalTransport {
        attempts: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl EventTransport for SignalTransport {
        async fn publish(&self, _: EventEnvelope) -> rustok_core::Result<()> {
            panic!("a signal must use its sealed, transactional publisher")
        }

        fn supports_transactional_writes(&self) -> bool {
            true
        }

        async fn write_contract_once_in_transaction(
            &self,
            transaction: &DatabaseTransaction,
            envelope: ContractEventEnvelope,
        ) -> Result<Uuid, ContractEventWriteOnceError> {
            let id = envelope.id();
            let receipt = workflow_step_execution::Entity::find_by_id(id)
                .one(transaction)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(receipt.status, StepExecutionStatus::Completed);
            transaction
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite,
                    "INSERT INTO test_signals (id, envelope) VALUES (?, ?)",
                    [
                        id.to_string().into(),
                        serde_json::to_string(&envelope).unwrap().into(),
                    ],
                ))
                .await
                .unwrap();
            if self.attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(ContractEventWriteOnceError::Unavailable);
            }
            Ok(id)
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::Outbox
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    async fn signal_workflow(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        trigger: &str,
        signal: &str,
    ) -> Uuid {
        let id = Uuid::new_v4();
        let now = Utc::now().fixed_offset();
        workflow::ActiveModel {
            id: Set(id),
            tenant_id: Set(tenant_id),
            name: Set(trigger.to_owned()),
            description: Set(None),
            status: Set(WorkflowStatus::Active),
            trigger_config: Set(serde_json::json!({"type":"event","event_type":trigger})),
            created_by: Set(None),
            created_at: Set(now),
            updated_at: Set(now),
            failure_count: Set(0),
            auto_disabled_at: Set(None),
            webhook_slug: Set(None),
            webhook_secret: Set(None),
        }
        .insert(db)
        .await
        .unwrap();
        workflow_step::ActiveModel {
            id: Set(Uuid::new_v4()), workflow_id: Set(id), position: Set(1),
            step_type: Set(StepType::EmitEvent),
            config: Set(serde_json::json!({"event_type":signal,"payload":{"private":"must stay local"},"max_retries":1,"retry_base_ms":0})),
            on_error: Set(OnError::Retry), timeout_ms: Set(None),
        }.insert(db).await.unwrap();
        id
    }

    async fn recorded_signals(db: &DatabaseConnection) -> Vec<ContractEventEnvelope> {
        db.query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT envelope FROM test_signals ORDER BY rowid",
        ))
        .await
        .unwrap()
        .into_iter()
        .map(|row| serde_json::from_str(&row.try_get::<String>("", "envelope").unwrap()).unwrap())
        .collect()
    }

    #[tokio::test]
    async fn emit_event_commits_with_receipt_and_dispatches_only_exact_acyclic_signal_triggers() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for migration in crate::migrations::migrations() {
            migration.up(&SchemaManager::new(&db)).await.unwrap();
        }
        db.execute_unprepared(
            "CREATE TABLE test_signals (id text PRIMARY KEY, envelope text NOT NULL);
             CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id text, module_slug text, enabled integer)",
        )
        .await
        .unwrap();
        let tenant_id = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let first =
            signal_workflow(&db, tenant_id, "workflow.signal.next.done", "order.created").await;
        let second =
            signal_workflow(&db, tenant_id, "workflow.signal.order.created", "next.done").await;
        signal_workflow(&db, tenant_id, "order.created", "unexpected").await;
        signal_workflow(&db, tenant_id, "workflow.signal.*", "unexpected").await;
        signal_workflow(
            &db,
            Uuid::new_v4(),
            "workflow.signal.order.created",
            "unexpected",
        )
        .await;

        let transport = Arc::new(SignalTransport {
            attempts: AtomicUsize::new(0),
        });
        let events = TransactionalEventBus::new(transport.clone());
        let service = crate::WorkflowService::new(db.clone()).with_event_bus(Some(events.clone()));
        let execution_id = service
            .trigger_manual(tenant_id, first, Some(actor), Value::Null, false)
            .await
            .unwrap();
        let envelopes = recorded_signals(&db).await;
        assert_eq!(
            envelopes.len(),
            1,
            "the failed insert and receipt rolled back before retry"
        );
        assert_eq!(transport.attempts.load(Ordering::SeqCst), 2);
        let envelope = &envelopes[0];
        assert_eq!(envelope.actor_id(), Some(actor));
        let ContractEventPayload::WorkflowSignal(signal) = envelope.payload().unwrap() else {
            panic!("expected a signal")
        };
        assert_eq!(signal.execution_id, execution_id);
        assert_eq!(signal.workflow_chain, vec![first]);
        assert!(
            !serde_json::to_string(envelope)
                .unwrap()
                .contains("must stay local")
        );

        let handler = crate::WorkflowTriggerHandler::with_event_bus(db.clone(), Some(events))
            .with_extensions(&crate::scenario::test_extensions());
        handler.handle_contract(envelope).await.unwrap();
        assert_eq!(recorded_signals(&db).await.len(), 1);
        crate::scenario::enable_test_author(&db, tenant_id).await;
        handler.handle_contract(envelope).await.unwrap();
        handler.handle_contract(envelope).await.unwrap();
        let envelopes = recorded_signals(&db).await;
        assert_eq!(envelopes.len(), 2);
        assert_eq!(envelopes[1].causation_id(), Some(envelope.id()));
        let ContractEventPayload::WorkflowSignal(signal) = envelopes[1].payload().unwrap() else {
            panic!("expected a signal")
        };
        assert_eq!(signal.workflow_chain, vec![first, second]);
        handler.handle_contract(&envelopes[1]).await.unwrap();
        assert_eq!(recorded_signals(&db).await.len(), 2);
        assert_eq!(transport.attempts.load(Ordering::SeqCst), 3);
    }

    struct ConfigCheckedAction(Arc<AtomicUsize>);

    #[async_trait::async_trait]
    impl WorkflowStep for ConfigCheckedAction {
        fn step_type(&self) -> &'static str {
            "action"
        }
        fn validate_config(&self, config: &Value) -> WorkflowResult<()> {
            if config["valid"] == true {
                Ok(())
            } else {
                Err(WorkflowError::InvalidStepConfig("invalid action".into()))
            }
        }
        async fn execute(
            &self,
            _config: &Value,
            context: StepContext,
        ) -> WorkflowResult<StepOutput> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(StepOutput::continue_with(context, Value::Null))
        }
    }

    #[tokio::test]
    async fn invalid_later_provider_prevents_first_effect_and_journal_admission() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for migration in crate::migrations::migrations() {
            migration.up(&SchemaManager::new(&db)).await.unwrap();
        }
        let tenant_id = Uuid::new_v4();
        let workflow_id = Uuid::new_v4();
        let now = Utc::now().fixed_offset();
        workflow::ActiveModel {
            id: Set(workflow_id),
            tenant_id: Set(tenant_id),
            name: Set("Before dispatch".into()),
            description: Set(None),
            status: Set(WorkflowStatus::Active),
            trigger_config: Set(serde_json::json!({"type":"manual"})),
            created_by: Set(None),
            created_at: Set(now),
            updated_at: Set(now),
            failure_count: Set(0),
            auto_disabled_at: Set(None),
            webhook_slug: Set(None),
            webhook_secret: Set(None),
        }
        .insert(&db)
        .await
        .unwrap();
        let step = |position, valid| workflow_step::Model {
            id: Uuid::new_v4(),
            workflow_id,
            position,
            step_type: StepType::Action,
            config: serde_json::json!({"valid":valid}),
            on_error: OnError::Skip,
            timeout_ms: None,
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let mut engine = WorkflowEngine::new(db.clone());
        engine.register_step(ConfigCheckedAction(calls.clone()));
        assert!(matches!(
            engine
                .execute(
                    workflow_id,
                    tenant_id,
                    None,
                    vec![step(1, true), step(2, false)],
                    serde_json::json!({})
                )
                .await,
            Err(WorkflowError::InvalidStepConfig(_))
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(
            workflow_execution::Entity::find()
                .all(&db)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            crate::entities::workflow_step_execution::Entity::find()
                .all(&db)
                .await
                .unwrap()
                .is_empty()
        );
    }

    struct AmbiguousHttp {
        calls: Arc<AtomicUsize>,
        misclassified_validation_error: bool,
    }

    #[async_trait::async_trait]
    impl WorkflowStep for AmbiguousHttp {
        fn step_type(&self) -> &'static str {
            "http"
        }

        async fn execute(
            &self,
            _config: &Value,
            _context: StepContext,
        ) -> WorkflowResult<StepOutput> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.misclassified_validation_error {
                // A plugin can misclassify a post-send failure. The engine
                // must not assume this label proves pre-effect validation.
                Err(WorkflowError::InvalidStepConfig(
                    "provider reported invalid request after accepting it".to_owned(),
                ))
            } else {
                Err(WorkflowError::StepFailed(
                    "remote request may have completed before response was lost".to_owned(),
                ))
            }
        }
    }

    struct RetryThenStopAction {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl WorkflowStep for RetryThenStopAction {
        fn step_type(&self) -> &'static str {
            "action"
        }

        async fn execute(
            &self,
            _config: &Value,
            context: StepContext,
        ) -> WorkflowResult<StepOutput> {
            let attempt = self.calls.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                Err(WorkflowError::StepFailed(
                    "transient pure step error".into(),
                ))
            } else {
                Ok(StepOutput::stop_with(
                    context,
                    serde_json::json!({"stopped_after_retry": true}),
                ))
            }
        }
    }

    struct SlowAction;

    #[async_trait::async_trait]
    impl WorkflowStep for SlowAction {
        fn step_type(&self) -> &'static str {
            "action"
        }

        async fn execute(
            &self,
            _config: &Value,
            context: StepContext,
        ) -> WorkflowResult<StepOutput> {
            tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
            Ok(StepOutput::continue_with(context, Value::Null))
        }
    }

    #[tokio::test]
    async fn configured_step_timeout_is_enforced_and_invalid_bounds_are_rejected() {
        let step_id = Uuid::new_v4();
        let mut step = workflow_step::Model {
            id: step_id,
            workflow_id: Uuid::new_v4(),
            position: 0,
            step_type: StepType::Action,
            config: Value::Null,
            on_error: OnError::Stop,
            timeout_ms: Some(1),
        };
        let result = execute_with_step_timeout(&SlowAction, &step, StepContext::default()).await;
        assert!(matches!(
            result,
            Err(WorkflowError::StepTimedOut { step_id: id, timeout_ms: 1 })
                if id == step_id
        ));

        for invalid in [0, -1, MAX_STEP_TIMEOUT_MS + 1] {
            step.timeout_ms = Some(invalid);
            assert!(matches!(
                execute_with_step_timeout(&SlowAction, &step, StepContext::default(),).await,
                Err(WorkflowError::InvalidStepConfig(_)),
            ));
        }
        step.timeout_ms = None;
        assert!(
            execute_with_step_timeout(&SlowAction, &step, StepContext::default(),)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn successful_retry_honors_stop_without_executing_following_step() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for migration in crate::migrations::migrations() {
            migration.up(&SchemaManager::new(&db)).await.unwrap();
        }
        let tenant_id = Uuid::new_v4();
        let workflow_id = Uuid::new_v4();
        let now = Utc::now().fixed_offset();
        workflow::ActiveModel {
            id: Set(workflow_id),
            tenant_id: Set(tenant_id),
            name: Set("Retry stop semantics".to_owned()),
            description: Set(None),
            status: Set(WorkflowStatus::Active),
            trigger_config: Set(serde_json::json!({"type":"manual"})),
            created_by: Set(None),
            created_at: Set(now),
            updated_at: Set(now),
            failure_count: Set(0),
            auto_disabled_at: Set(None),
            webhook_slug: Set(None),
            webhook_secret: Set(None),
        }
        .insert(&db)
        .await
        .unwrap();

        let first = workflow_step::ActiveModel {
            id: Set(Uuid::new_v4()),
            workflow_id: Set(workflow_id),
            position: Set(1),
            step_type: Set(StepType::Action),
            config: Set(serde_json::json!({"max_retries":1,"retry_base_ms":0})),
            on_error: Set(OnError::Retry),
            timeout_ms: Set(None),
        }
        .insert(&db)
        .await
        .unwrap();
        let second = workflow_step::ActiveModel {
            id: Set(Uuid::new_v4()),
            workflow_id: Set(workflow_id),
            position: Set(2),
            step_type: Set(StepType::Action),
            config: Set(Value::Null),
            on_error: Set(OnError::Stop),
            timeout_ms: Set(None),
        }
        .insert(&db)
        .await
        .unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let mut engine = WorkflowEngine::new(db.clone());
        engine.register_step(RetryThenStopAction {
            calls: Arc::clone(&calls),
        });
        let execution_id = engine
            .execute(
                workflow_id,
                tenant_id,
                None,
                vec![first.clone(), second],
                serde_json::json!({}),
            )
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let rows = crate::entities::workflow_step_execution::Entity::find()
            .filter(crate::entities::workflow_step_execution::Column::ExecutionId.eq(execution_id))
            .all(&db)
            .await
            .unwrap();
        assert_eq!(
            rows.len(),
            1,
            "a stop after retry must not admit another step"
        );
        assert_eq!(rows[0].step_id, first.id);
        assert_eq!(rows[0].status, StepExecutionStatus::Completed);
    }

    #[tokio::test]
    async fn ambiguous_external_failure_never_retries_or_replays_trigger() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for migration in crate::migrations::migrations() {
            migration.up(&SchemaManager::new(&db)).await.unwrap();
        }
        let now = Utc::now().fixed_offset();
        let tenant_id = Uuid::new_v4();
        let workflow_id = Uuid::new_v4();
        let trigger_id = Uuid::new_v4();

        workflow::ActiveModel {
            id: Set(workflow_id),
            tenant_id: Set(tenant_id),
            name: Set("Ambiguous external effect".into()),
            description: Set(None),
            status: Set(WorkflowStatus::Active),
            trigger_config: Set(serde_json::json!({"type":"event","event_type":"test"})),
            created_by: Set(None),
            created_at: Set(now),
            updated_at: Set(now),
            failure_count: Set(0),
            auto_disabled_at: Set(None),
            webhook_slug: Set(None),
            webhook_secret: Set(None),
        }
        .insert(&db)
        .await
        .unwrap();
        let step = workflow_step::ActiveModel {
            id: Set(Uuid::new_v4()),
            workflow_id: Set(workflow_id),
            position: Set(1),
            step_type: Set(StepType::Http),
            config: Set(serde_json::json!({"max_retries":10})),
            on_error: Set(OnError::Retry),
            timeout_ms: Set(None),
        }
        .insert(&db)
        .await
        .unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let mut engine = WorkflowEngine::new(db.clone());
        engine.register_step(AmbiguousHttp {
            calls: Arc::clone(&calls),
            misclassified_validation_error: false,
        });
        for _ in 0..2 {
            assert!(matches!(
                engine
                    .execute(
                        workflow_id,
                        tenant_id,
                        Some(trigger_id),
                        vec![step.clone()],
                        Value::Null,
                    )
                    .await,
                Err(WorkflowError::ExecutionOutcomeUncertain(_))
            ));
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let execution = workflow_execution::Entity::find()
            .filter(workflow_execution::Column::TriggerEventId.eq(trigger_id))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(execution.status, ExecutionStatus::ReconciliationRequired);
        let step_record = crate::entities::workflow_step_execution::Entity::find()
            .filter(crate::entities::workflow_step_execution::Column::ExecutionId.eq(execution.id))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            step_record.status,
            StepExecutionStatus::ReconciliationRequired
        );

        let validation_trigger = Uuid::new_v4();
        let mut engine = WorkflowEngine::new(db.clone());
        engine.register_step(AmbiguousHttp {
            calls: Arc::clone(&calls),
            misclassified_validation_error: true,
        });
        for _ in 0..2 {
            assert!(matches!(
                engine
                    .execute(
                        workflow_id,
                        tenant_id,
                        Some(validation_trigger),
                        vec![step.clone()],
                        Value::Null,
                    )
                    .await,
                Err(WorkflowError::ExecutionOutcomeUncertain(_)),
            ));
        }
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "even a validation-labelled post-send error must not be retried"
        );
        let execution = workflow_execution::Entity::find()
            .filter(workflow_execution::Column::TriggerEventId.eq(validation_trigger))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(execution.status, ExecutionStatus::ReconciliationRequired);
    }
}
