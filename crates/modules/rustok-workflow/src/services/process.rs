//! Native admission and durable activity dispatch through the Workflow engine.
use async_trait::async_trait;
use chrono::Utc;
use rustok_api::{AuthContext, Permission, PortActor, has_effective_permission};
use rustok_core::ModuleRuntimeExtensions;
pub use rustok_workflow_ports::process::{
    Activity, ActivityContext, ActivityError, ActivityRegistry, Process, ProcessFactory,
    ProcessPlan, ProcessPort,
};
use rustok_workflow_ports::process::{ActivityId, Operation, ProcessRequest};
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, IntoActiveModel, QueryFilter, QueryOrder, Set,
    TransactionTrait, sea_query::OnConflict,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

use super::{WorkflowEngine, continuation::validate_wait, engine::validate_step_timeout_ms};
use crate::{
    WorkflowError, WorkflowResult,
    entities::{
        OnError, StepType, WorkflowActiveModel, WorkflowEntity, WorkflowStatus, WorkflowStep,
        WorkflowStepEntity, workflow, workflow_step,
    },
    steps::{StepContext, StepOutput},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivityConfig {
    activity: ActivityId,
    undo: Option<Undo>,
    compensates: Option<Uuid>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Undo {
    activity: ActivityId,
    timeout_ms: i64,
}

fn milliseconds(duration: Duration) -> WorkflowResult<i64> {
    if duration.is_zero() || !duration.subsec_nanos().is_multiple_of(1_000_000) {
        return Err(WorkflowError::InvalidStepConfig(
            "A wait must be a positive whole number of milliseconds".into(),
        ));
    }
    i64::try_from(duration.as_millis())
        .map_err(|_| WorkflowError::InvalidStepConfig("Wait duration is too large".into()))
}

pub fn process_port(
    db: DatabaseConnection,
    extensions: &ModuleRuntimeExtensions,
) -> Arc<dyn ProcessPort> {
    Arc::new(WorkflowEngine::new(db).with_extensions(extensions))
}

#[async_trait]
impl ProcessPort for WorkflowEngine {
    async fn admit_process(
        &self,
        auth: &AuthContext,
        command_id: Uuid,
        request: ProcessRequest,
    ) -> WorkflowResult<Uuid> {
        let actor = auth.port_actor();
        let actor_id = Uuid::parse_str(&actor.id)
            .map_err(|_| WorkflowError::InvalidTriggerConfig("Invalid process actor".into()))?;
        if command_id.is_nil()
            || auth.tenant_id.is_nil()
            || actor_id.is_nil()
            || !has_effective_permission(&auth.permissions, &Permission::WORKFLOWS_EXECUTE)
        {
            return Err(WorkflowError::InvalidTriggerConfig(
                "Process admission requires a command ID and an authorized principal".into(),
            ));
        }

        let (key, revision, operations, value) = request.into_parts();
        self.require_enabled(auth.tenant_id, "workflow").await?;
        let name = format!("process:{key}:{revision}");
        let workflow_id = Uuid::new_v5(&auth.tenant_id, name.as_bytes());
        let steps = self
            .compile_plan(auth.tenant_id, workflow_id, operations)
            .await?;
        let mut context = json!({"process_actor": actor});
        context["process_value"] = value;
        self.install_process(
            auth,
            workflow_id,
            name,
            json!({"type":"process", "key": key, "revision": revision}),
            &steps,
        )
        .await?;
        self.execute_native(
            workflow_id,
            auth.tenant_id,
            Some(command_id),
            steps,
            context,
            actor_id,
        )
        .await
    }
}

impl WorkflowEngine {
    pub fn with_activities(mut self, activities: ActivityRegistry) -> Self {
        self.activities = activities;
        self
    }

    /// Admit once per tenant, process revision and caller-supplied command ID.
    /// The returned ID identifies the run, including waits and failed outcomes.
    pub async fn start_process<P: Process>(
        &self,
        auth: &AuthContext,
        command_id: Uuid,
        input: P::Input,
    ) -> WorkflowResult<Uuid> {
        self.admit_process(auth, command_id, ProcessRequest::new::<P>(input)?)
            .await
    }
    async fn require_enabled(&self, tenant_id: Uuid, module: &str) -> WorkflowResult<()> {
        if !self.modules_enabled(tenant_id, &[module]).await? {
            return Err(WorkflowError::NotActive(format!(
                "Module {module} is disabled"
            )));
        }
        Ok(())
    }

    async fn compile_plan(
        &self,
        tenant_id: Uuid,
        workflow_id: Uuid,
        operations: Vec<Operation>,
    ) -> WorkflowResult<Vec<WorkflowStep>> {
        if operations.is_empty() || operations.len() > 256 {
            return Err(WorkflowError::InvalidStepConfig(
                "A native process requires 1 to 256 steps".into(),
            ));
        }
        let mut checked = std::collections::HashSet::new();
        let mut steps = Vec::with_capacity(operations.len());
        for (index, operation) in operations.into_iter().enumerate() {
            let (step_type, config, timeout_ms) = match operation {
                Operation::Activity(binding, undo) => {
                    for item in std::iter::once(&binding).chain(undo.as_ref()) {
                        self.activities.check(item)?;
                        if checked.insert(item.id.module.clone()) {
                            self.require_enabled(tenant_id, &item.id.module).await?;
                        }
                    }
                    let config = ActivityConfig {
                        activity: binding.id,
                        undo: undo.map(|item| Undo {
                            activity: item.id,
                            timeout_ms: item.timeout_ms,
                        }),
                        compensates: None,
                    };
                    (
                        StepType::Activity,
                        serde_json::to_value(config)?,
                        Some(binding.timeout_ms),
                    )
                }
                Operation::Delay(duration) => (
                    StepType::Delay,
                    json!({"delay_ms": milliseconds(duration)?}),
                    None,
                ),
                Operation::WaitForSignal(signal, timeout) => (
                    StepType::WaitForSignal,
                    json!({"signal": signal}),
                    timeout.map(milliseconds).transpose()?,
                ),
            };
            let step = WorkflowStep {
                id: Uuid::new_v5(&workflow_id, &(index as u32).to_be_bytes()),
                workflow_id,
                position: index as i32,
                step_type,
                config,
                on_error: OnError::Stop,
                timeout_ms,
            };
            validate_step_timeout_ms(step.timeout_ms)?;
            if step.step_type != StepType::Activity {
                validate_wait(&step)?;
            }
            steps.push(step);
        }
        compensation_plan(&steps)?;
        Ok(steps)
    }
    // Election by primary key ensures that concurrent first starts observe a
    // complete immutable definition. A changed plan requires a new revision.
    async fn install_process(
        &self,
        auth: &AuthContext,
        id: Uuid,
        name: String,
        trigger: Value,
        steps: &[WorkflowStep],
    ) -> WorkflowResult<()> {
        let now = Utc::now().fixed_offset();
        let txn = self.db.begin().await?;
        let inserted = WorkflowEntity::insert(WorkflowActiveModel {
            id: Set(id),
            tenant_id: Set(auth.tenant_id),
            name: Set(name.clone()),
            description: Set(None),
            status: Set(WorkflowStatus::Active),
            trigger_config: Set(trigger.clone()),
            created_by: Set(auth.human_user_id()),
            created_at: Set(now),
            updated_at: Set(now),
            failure_count: Set(0),
            auto_disabled_at: Set(None),
            webhook_slug: Set(None),
            webhook_secret: Set(None),
        })
        .on_conflict(
            OnConflict::column(workflow::Column::Id)
                .do_nothing()
                .to_owned(),
        )
        .exec_without_returning(&txn)
        .await?;
        if inserted == 1 {
            WorkflowStepEntity::insert_many(
                steps
                    .iter()
                    .cloned()
                    .map(IntoActiveModel::into_active_model),
            )
            .exec_without_returning(&txn)
            .await?;
        } else {
            let definition = WorkflowEntity::find_by_id(id)
                .filter(workflow::Column::TenantId.eq(auth.tenant_id))
                .one(&txn)
                .await?
                .ok_or(WorkflowError::NotFound(id))?;
            if definition.status != WorkflowStatus::Active {
                return Err(WorkflowError::NotActive(definition.status.to_string()));
            }
            let stored = WorkflowStepEntity::find()
                .filter(workflow_step::Column::WorkflowId.eq(id))
                .order_by_asc(workflow_step::Column::Position)
                .all(&txn)
                .await?;
            if definition.trigger_config != trigger || definition.name != name || stored != steps {
                return Err(WorkflowError::InvalidTriggerConfig(
                    "Process definition changed without a revision change".into(),
                ));
            }
        }
        txn.commit().await?;
        Ok(())
    }

    pub(super) async fn execute_activity(
        &self,
        tenant_id: Uuid,
        execution_id: Uuid,
        step: &WorkflowStep,
        mut context: StepContext,
        actor_id: Uuid,
    ) -> WorkflowResult<StepOutput> {
        let config: ActivityConfig = serde_json::from_value(step.config.clone())?;
        let actor: PortActor = serde_json::from_value(context.data["process_actor"].clone())?;
        if actor_id.is_nil() || actor.id != actor_id.to_string() {
            return Err(WorkflowError::InvalidStepConfig(
                "Missing authenticated actor".into(),
            ));
        }
        let input = match config.compensates {
            Some(id) => context.data["process_receipts"].get(id.to_string()),
            None => context.get("process_value"),
        }
        .ok_or_else(|| {
            WorkflowError::InvalidStepConfig("Missing activity input or receipt".into())
        })?;
        let timeout = step
            .timeout_ms
            .ok_or_else(|| WorkflowError::InvalidStepConfig("Missing activity deadline".into()))?;
        validate_step_timeout_ms(Some(timeout))?;
        let call = async {
            self.require_enabled(tenant_id, "workflow").await?;
            self.require_enabled(tenant_id, &config.activity.module)
                .await?;
            let key = super::continuation::effect_key(tenant_id, execution_id, step.id);
            self.activities
                .dispatch(
                    &config.activity,
                    ActivityContext {
                        tenant_id,
                        actor,
                        execution_id,
                        effect_key: &key,
                        signal: context.get("signal"),
                    },
                    input.clone(),
                )
                .await
        };
        let output = tokio::time::timeout(Duration::from_millis(timeout as u64), call)
            .await
            .map_err(|_| WorkflowError::StepTimedOut {
                step_id: step.id,
                timeout_ms: timeout as u64,
            })??;
        if config.undo.is_some() {
            context.data["process_receipts"][step.id.to_string()] = output.clone();
        }
        if config.compensates.is_none() {
            context.set("process_value", output.clone());
        }
        Ok(StepOutput::continue_with(context, output))
    }
}

/// Only the engine's successful forward receipts participate. Reversals have
/// separate effect IDs and cannot recursively schedule another compensation.
pub(super) fn compensation_plan(confirmed: &[WorkflowStep]) -> WorkflowResult<Vec<WorkflowStep>> {
    let mut reverse = Vec::new();
    for step in confirmed
        .iter()
        .rev()
        .filter(|s| s.step_type == StepType::Activity)
    {
        let config: ActivityConfig = serde_json::from_value(step.config.clone())?;
        if let Some(undo) = config.undo {
            validate_step_timeout_ms(Some(undo.timeout_ms))?;
            reverse.push(WorkflowStep {
                id: Uuid::new_v5(&step.id, b"compensate"),
                workflow_id: step.workflow_id,
                position: step.position,
                step_type: StepType::Activity,
                config: serde_json::to_value(ActivityConfig {
                    activity: undo.activity,
                    undo: None,
                    compensates: Some(step.id),
                })?,
                on_error: OnError::Stop,
                timeout_ms: Some(undo.timeout_ms),
            });
        }
    }
    Ok(reverse)
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
