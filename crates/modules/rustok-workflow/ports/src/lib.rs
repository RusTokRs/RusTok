//! Public contracts for native contributions and scenario admission.
use async_trait::async_trait;
use rustok_core::{ModuleRuntimeExtensions, events::TransactionalEventBus};
use sea_orm::DatabaseConnection;
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

pub mod error;
pub mod process;
pub use error::{WorkflowError, WorkflowResult};

/// Context passed between workflow steps during execution.
/// Steps can read from and write to the context.
#[derive(Debug, Clone)]
pub struct StepContext {
    /// Data available to steps — starts with trigger event payload, enriched by each step
    pub data: Value,
    pub effect_key: Option<String>,
    pub tenant_id: Option<Uuid>,
    /// Authenticated origin, if the trigger has a human actor. Never payload data.
    pub actor_id: Option<Uuid>,
}

impl Default for StepContext {
    fn default() -> Self {
        Self {
            tenant_id: None,
            actor_id: None,
            effect_key: None,
            data: Value::Object(serde_json::Map::new()),
        }
    }
}

impl StepContext {
    pub fn new(data: Value) -> Self {
        Self {
            data,
            ..Default::default()
        }
    }

    /// Bind outbound effects exclusively to journal metadata. Payload fields
    /// cannot choose a principal or change an idempotency key during replay.
    pub fn effect_context(&self) -> WorkflowResult<rustok_api::PortContext> {
        let id = self.tenant_id.filter(|id| !id.is_nil()).ok_or_else(|| {
            WorkflowError::InvalidTriggerConfig("Missing execution tenant".into())
        })?;
        let key = self
            .effect_key
            .as_deref()
            .filter(|key| !key.is_empty())
            .ok_or_else(|| {
                WorkflowError::InvalidStepConfig("Missing execution effect key".into())
            })?;
        let actor = match self.actor_id {
            Some(id) if id.is_nil() => {
                return Err(WorkflowError::InvalidTriggerConfig(
                    "Invalid execution actor".into(),
                ));
            }
            Some(id) => rustok_api::PortActor::user(id.to_string()),
            None => rustok_api::PortActor::service("workflow"),
        };
        Ok(rustok_api::PortContext::new(
            id.to_string(),
            actor,
            rustok_api::PLATFORM_FALLBACK_LOCALE,
            key,
        )
        .with_idempotency_key(key))
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.data.get(key)
    }

    pub fn set(&mut self, key: impl Into<String>, value: Value) {
        if !self.data.is_object() {
            self.data = Value::Object(serde_json::Map::new());
        }
        if let Value::Object(ref mut map) = self.data {
            map.insert(key.into(), value);
        }
    }
}

/// Output produced by a single step execution.
#[derive(Debug, Clone)]
pub struct StepOutput {
    /// Updated context after this step (merged with previous)
    pub context: StepContext,
    /// Raw output data for logging
    pub data: Value,
    /// Whether execution should continue to the next step
    pub should_continue: bool,
}

impl StepOutput {
    pub fn continue_with(context: StepContext, data: Value) -> Self {
        Self {
            context,
            data,
            should_continue: true,
        }
    }

    pub fn stop_with(context: StepContext, data: Value) -> Self {
        Self {
            context,
            data,
            should_continue: false,
        }
    }
}

/// Trait implemented by every workflow step type.
#[async_trait]
pub trait WorkflowStep: Send + Sync {
    /// Name of this step type for logging
    fn step_type(&self) -> &'static str;

    /// Pure configuration admission: no network, database or side effects.
    /// Providers must reject invalid static inputs here, using the same parser
    /// as execution. Existing providers without static configuration can keep
    /// the default.
    fn validate_config(&self, _config: &Value) -> WorkflowResult<()> {
        Ok(())
    }

    /// Check current provider authority before the first effect of a plan.
    /// Workflow calls validate_config separately; this check must not dispatch.
    /// A binding must recheck authority at dispatch.
    async fn validate_admission(&self, _config: &Value, _tenant: Uuid) -> WorkflowResult<()> {
        Ok(())
    }

    /// Execute the step, returning updated context or an error.
    async fn execute(&self, config: &Value, context: StepContext) -> WorkflowResult<StepOutput>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_step_context_default_and_set() {
        let mut ctx = StepContext::default();
        assert!(ctx.data.is_object());
        ctx.set("foo", json!("bar"));
        assert_eq!(ctx.get("foo"), Some(&json!("bar")));
    }

    #[test]
    fn test_step_context_set_from_null() {
        let mut ctx = StepContext::new(Value::Null);
        ctx.set("greeting", json!("hello"));
        assert_eq!(ctx.get("greeting"), Some(&json!("hello")));
    }

    #[test]
    fn test_step_output_constructors() {
        let ctx = StepContext::default();
        let data = json!({ "status": "ok" });
        let cont = StepOutput::continue_with(ctx.clone(), data.clone());
        assert!(cont.should_continue);
        assert_eq!(cont.data, data);

        let stop = StepOutput::stop_with(ctx, data.clone());
        assert!(!stop.should_continue);
        assert_eq!(stop.data, data);
    }
}

/// Only declarative steps may be proposed by an authoring module.
#[derive(Clone, Debug)]
pub struct ScenarioStep {
    pub kind: &'static str,
    pub config: Value,
}

#[derive(Clone, Debug)]
pub struct ScenarioDraft {
    pub name: String,
    pub description: String,
    pub trigger: Value,
    pub steps: Vec<ScenarioStep>,
}

/// Server-to-server admission after transport authentication and authorization.
/// The owner validates every step and persists the complete draft atomically.
#[async_trait]
pub trait ScenarioPort: Send + Sync {
    async fn create_draft(
        &self,
        tenant: Uuid,
        actor: Option<Uuid>,
        draft: ScenarioDraft,
    ) -> WorkflowResult<Uuid>;
    async fn receive(
        &self,
        tenant: Uuid,
        slug: &str,
        body: &[u8],
        signature: Option<&str>,
    ) -> WorkflowResult<Vec<Uuid>>;
}

#[derive(Clone, Copy)]
pub struct ScenarioFactory(
    pub  fn(
        DatabaseConnection,
        Option<TransactionalEventBus>,
        &ModuleRuntimeExtensions,
    ) -> Arc<dyn ScenarioPort>,
);

/// Native GraphQL adapter. The caller submits only the draft. Neither the
/// storage handle nor the authenticated author can be replaced by the draft.
#[cfg(feature = "graphql")]
pub struct ScenarioDraftWriter<'a> {
    port: Arc<dyn ScenarioPort>,
    author: &'a rustok_api::AuthContext,
    locale: String,
}

#[cfg(feature = "graphql")]
impl<'a> ScenarioDraftWriter<'a> {
    pub fn from_graphql(ctx: &'a async_graphql::Context<'_>) -> async_graphql::Result<Self> {
        let author = rustok_api::graphql::require_bound_graphql_auth(
            ctx,
            &[rustok_api::Permission::WORKFLOWS_CREATE],
            "workflows:create required",
        )?;
        let extensions = ctx.data::<Arc<ModuleRuntimeExtensions>>()?;
        let factory = extensions
            .get::<ScenarioFactory>()
            .ok_or_else(|| async_graphql::Error::new("Workflow provider unavailable"))?;
        let port = (factory.0)(
            ctx.data::<DatabaseConnection>()?.clone(),
            ctx.data_opt::<TransactionalEventBus>().cloned(),
            extensions,
        );
        Ok(Self {
            port,
            author,
            locale: rustok_api::graphql::resolve_graphql_locale(ctx, None),
        })
    }

    pub fn generator_context(&self, correlation: &str) -> rustok_api::PortContext {
        rustok_api::PortContext::new(
            self.author.tenant_id.to_string(),
            self.author.port_actor(),
            self.locale.as_str(),
            correlation,
        )
    }

    pub async fn create_draft(&self, draft: ScenarioDraft) -> WorkflowResult<Uuid> {
        self.port
            .create_draft(self.author.tenant_id, self.author.human_user_id(), draft)
            .await
    }
}

/// The declaring module owns each contributed step. A contribution cannot
/// shadow a control instruction or replace another owner's binding.
#[derive(Default, Clone)]
pub struct StepProviders(Vec<(&'static str, Arc<dyn WorkflowStep>)>);

impl StepProviders {
    pub fn register(
        extensions: &mut ModuleRuntimeExtensions,
        step: impl WorkflowStep + 'static,
    ) -> rustok_core::Result<()> {
        let owner = extensions.registering_module_slug().ok_or_else(|| {
            rustok_core::Error::Internal("Workflow step requires module registration".into())
        })?;
        let providers = extensions.get_or_insert_with(Self::default);
        let kind = step.step_type();
        if !matches!(
            kind,
            "condition" | "http" | "transform" | "notify" | "alloy_script" | "action"
        ) || providers
            .0
            .iter()
            .any(|(_, existing)| existing.step_type() == kind)
        {
            return Err(rustok_core::Error::Internal(format!(
                "Invalid or duplicate workflow step {kind}"
            )));
        }
        providers.0.push((owner, Arc::new(step)));
        Ok(())
    }

    pub fn entries(&self) -> impl Iterator<Item = (&'static str, Arc<dyn WorkflowStep>)> + '_ {
        self.0.iter().cloned()
    }
}

/// The installed authoring module. Contributor identity comes from registration,
/// never a slug supplied by a scenario, GraphQL input or webhook.
#[derive(Clone, Copy)]
pub struct ScenarioAuthor(&'static str);

impl ScenarioAuthor {
    pub fn register(extensions: &mut ModuleRuntimeExtensions) -> rustok_core::Result<()> {
        let owner = extensions.registering_module_slug().ok_or_else(|| {
            rustok_core::Error::Internal("Scenario author requires module registration".into())
        })?;
        if extensions.contains::<Self>() {
            return Err(rustok_core::Error::Internal(
                "Duplicate scenario author".into(),
            ));
        }
        extensions.insert(Self(owner));
        Ok(())
    }

    pub fn slug(self) -> &'static str {
        self.0
    }
}
