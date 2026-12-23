use async_trait::async_trait;
use rustok_core::ModuleRuntimeExtensions;
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

use super::{StepContext, StepOutput, WorkflowStep};
use crate::error::{WorkflowError, WorkflowResult};

/// Verified execution scope supplied independently of tenant-controlled JSON.
#[derive(Debug, Clone)]
pub struct ScriptInvocation {
    pub tenant_id: Uuid,
    pub actor_id: Option<Uuid>,
    pub effect_key: Option<String>,
}

/// Abstract interface for a tenant-scoped script owner. It must authorize
/// the script and scope itself and must not derive identity from params.
#[async_trait]
pub trait ScriptRunner: Send + Sync {
    async fn run_script(
        &self,
        scope: ScriptInvocation,
        script_name: &str,
        params: Value,
    ) -> WorkflowResult<Value>;
}

/// Optional generator contributed by a module through runtime registration.
/// The host never injects a script service into the Automation GraphQL schema.
#[derive(Clone)]
pub struct ScenarioGenerator {
    owner: &'static str,
    runner: Arc<dyn ScriptRunner>,
}

impl ScenarioGenerator {
    pub fn register(
        extensions: &mut ModuleRuntimeExtensions,
        runner: Arc<dyn ScriptRunner>,
    ) -> rustok_core::Result<()> {
        let owner = extensions.registering_module_slug().ok_or_else(|| {
            rustok_core::Error::Internal("Scenario generator requires module registration".into())
        })?;
        if extensions.get::<Self>().is_some() {
            return Err(rustok_core::Error::Internal(
                "Duplicate scenario generator".into(),
            ));
        }
        extensions.insert(Self { owner, runner });
        Ok(())
    }
    pub fn owner(&self) -> &'static str {
        self.owner
    }
    pub async fn generate(
        &self,
        scope: ScriptInvocation,
        description: String,
    ) -> WorkflowResult<Value> {
        self.runner
            .run_script(
                scope,
                "system/generate_workflow",
                serde_json::json!({"description":description}),
            )
            .await
    }
}

/// Workflow step that executes a Rhai script via the Alloy scripting engine.
///
/// Step config format:
/// ```json
/// {
///   "script_name": "generate_invoice",
///   "params": { "order_id": "{{context.order_id}}" }
/// }
/// ```
pub struct AlloyScriptStep {
    runner: std::sync::Arc<dyn ScriptRunner>,
}

impl AlloyScriptStep {
    pub fn new(runner: std::sync::Arc<dyn ScriptRunner>) -> Self {
        Self { runner }
    }
}

#[async_trait]
impl WorkflowStep for AlloyScriptStep {
    fn step_type(&self) -> &'static str {
        "alloy_script"
    }

    fn validate_config(&self, config: &Value) -> WorkflowResult<()> {
        parse_config(config).map(|_| ())
    }

    async fn execute(&self, config: &Value, context: StepContext) -> WorkflowResult<StepOutput> {
        let (script_name, params) = parse_config(config)?;
        let tenant_id = context.tenant_id.filter(|id| !id.is_nil()).ok_or_else(|| {
            WorkflowError::InvalidTriggerConfig("Missing execution tenant".into())
        })?;
        let effect_key = context
            .effect_key
            .clone()
            .filter(|key| !key.is_empty())
            .ok_or_else(|| {
                WorkflowError::InvalidStepConfig("Missing execution effect key".into())
            })?;
        let result = self
            .runner
            .run_script(
                ScriptInvocation {
                    tenant_id,
                    actor_id: context.actor_id,
                    effect_key: Some(effect_key),
                },
                script_name,
                params,
            )
            .await?;

        let mut new_context = context.clone();
        new_context.set("alloy_result", result.clone());

        Ok(StepOutput::continue_with(
            new_context,
            serde_json::json!({ "script": script_name, "result": result }),
        ))
    }
}

fn parse_config(config: &Value) -> WorkflowResult<(&str, Value)> {
    let script_name = config["script_name"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= 512)
        .ok_or_else(|| {
            WorkflowError::InvalidStepConfig("alloy_script requires a bounded script_name".into())
        })?;
    let params = config
        .get("params")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    if !params.is_object() {
        return Err(WorkflowError::InvalidStepConfig(
            "alloy_script params must be an object".into(),
        ));
    }
    Ok((script_name, params))
}
