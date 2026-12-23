use crate::templates::{BUILTIN_TEMPLATES, WorkflowTemplate};
use async_graphql::{Context, Object, Result, SimpleObject};
use rustok_api::{
    Permission,
    graphql::{extract_graphql_context, require_graphql_auth, require_modules_enabled},
};
use rustok_core::ModuleRuntimeExtensions;
use rustok_workflow_ports::{ScenarioDraft, ScenarioFactory};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Default)]
pub struct AutomationQuery;

#[Object]
impl AutomationQuery {
    async fn workflow_templates(&self, ctx: &Context<'_>) -> Result<Vec<GqlWorkflowTemplate>> {
        require_modules_enabled(ctx, &["workflow", "automation"]).await?;
        if ctx.data::<rustok_api::AuthContext>()?.tenant_id
            != ctx.data::<rustok_api::TenantContext>()?.id
        {
            return Err(async_graphql::Error::new("The active tenant changed"));
        }
        require_graphql_auth(
            ctx,
            &[Permission::WORKFLOWS_READ],
            "workflows:read required",
        )?;
        Ok(BUILTIN_TEMPLATES.iter().map(Into::into).collect())
    }
}

#[derive(Default)]
pub struct AutomationMutation;

#[Object]
impl AutomationMutation {
    async fn generate_workflow_from_description(
        &self,
        ctx: &Context<'_>,
        description: String,
    ) -> Result<Uuid> {
        require_modules_enabled(ctx, &["workflow", "automation"]).await?;
        if ctx.data::<rustok_api::AuthContext>()?.tenant_id
            != ctx.data::<rustok_api::TenantContext>()?.id
        {
            return Err(async_graphql::Error::new("The active tenant changed"));
        }
        let (db, tenant) = extract_graphql_context(ctx)?;
        let auth = require_graphql_auth(
            ctx,
            &[Permission::WORKFLOWS_CREATE],
            "workflows:create required",
        )?;
        if description.trim().is_empty() || description.len() > 4096 {
            return Err(async_graphql::Error::new(
                "Description must contain 1 to 4096 bytes",
            ));
        }
        let extensions = ctx.data::<Arc<ModuleRuntimeExtensions>>()?;
        let generator = extensions
            .get::<crate::steps::alloy_script::ScenarioGenerator>()
            .ok_or_else(|| async_graphql::Error::new("Scenario generator unavailable"))?;
        require_modules_enabled(ctx, &[generator.owner()]).await?;
        let generated = generator
            .generate(
                crate::steps::alloy_script::ScriptInvocation {
                    tenant_id: tenant.id,
                    actor_id: auth.human_user_id(),
                    effect_key: None,
                },
                description.clone(),
            )
            .await
            .map_err(|_| async_graphql::Error::new("Scenario generation failed"))?;
        let invalid = || async_graphql::Error::new("Unsupported generated scenario");
        let mut steps = Vec::new();
        let generated_steps = generated["steps"]
            .as_array()
            .filter(|steps| (1..=128).contains(&steps.len()))
            .ok_or_else(invalid)?;
        for step in generated_steps {
            let kind = match step["step_type"].as_str() {
                Some("condition") => "condition",
                Some("transform") => "transform",
                Some("emit_event") => "emit_event",
                Some("delay") => "delay",
                _ => return Err(invalid()),
            };
            steps.push(rustok_workflow_ports::ScenarioStep {
                kind,
                config: step.get("config").cloned().ok_or_else(invalid)?,
            });
        }
        let factory = extensions
            .get::<ScenarioFactory>()
            .ok_or_else(|| async_graphql::Error::new("Workflow provider unavailable"))?;
        (factory.0)(db.clone(), None, extensions)
            .create_draft(
                tenant.id,
                auth.human_user_id(),
                ScenarioDraft {
                    name: generated["name"].as_str().ok_or_else(invalid)?.to_string(),
                    description,
                    trigger: serde_json::json!({"type":"manual"}),
                    steps,
                },
            )
            .await
            .map_err(|_| invalid())
    }

    async fn create_workflow_from_template(
        &self,
        ctx: &Context<'_>,
        template_id: String,
        name: String,
    ) -> Result<Uuid> {
        require_modules_enabled(ctx, &["workflow", "automation"]).await?;
        if ctx.data::<rustok_api::AuthContext>()?.tenant_id
            != ctx.data::<rustok_api::TenantContext>()?.id
        {
            return Err(async_graphql::Error::new("The active tenant changed"));
        }
        let (db, tenant) = extract_graphql_context(ctx)?;
        let auth = require_graphql_auth(
            ctx,
            &[Permission::WORKFLOWS_CREATE],
            "workflows:create required",
        )?;
        let template = BUILTIN_TEMPLATES
            .iter()
            .find(|t| t.id == template_id.trim())
            .ok_or_else(|| async_graphql::Error::new("Unknown automation template"))?;
        let extensions = ctx.data::<Arc<ModuleRuntimeExtensions>>()?;
        let factory = extensions
            .get::<ScenarioFactory>()
            .ok_or_else(|| async_graphql::Error::new("Workflow provider unavailable"))?;
        let port = (factory.0)(
            db.clone(),
            ctx.data_opt::<rustok_core::events::TransactionalEventBus>()
                .cloned(),
            extensions,
        );
        port.create_draft(
            tenant.id,
            auth.human_user_id(),
            ScenarioDraft {
                name,
                description: template.description.to_owned(),
                trigger: template.trigger_config.clone(),
                steps: template.steps.clone(),
            },
        )
        .await
        .map_err(|_| async_graphql::Error::new("Automation draft could not be created"))
    }
}
#[derive(SimpleObject)]
pub struct GqlWorkflowTemplate {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub trigger_config: Value,
}

impl From<&WorkflowTemplate> for GqlWorkflowTemplate {
    fn from(template: &WorkflowTemplate) -> Self {
        Self {
            id: template.id.to_string(),
            name: template.name.to_string(),
            description: template.description.to_string(),
            category: template.category.to_string(),
            trigger_config: template.trigger_config.clone(),
        }
    }
}
