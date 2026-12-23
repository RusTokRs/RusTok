use async_graphql::{Context, Object, Result};
use rustok_api::Permission;
use rustok_api::graphql::{extract_graphql_context, require_module_enabled};
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

use crate::{
    CreateWorkflowInput, CreateWorkflowStepInput, UpdateWorkflowInput, UpdateWorkflowStepInput,
    WorkflowService, entities::WorkflowStatus,
};

use super::{MODULE_SLUG, require_workflow_permission, types::*};

#[derive(Default)]
pub struct WorkflowMutation;

#[Object]
impl WorkflowMutation {
    async fn reconcile_workflow_cron_firing(
        &self,
        ctx: &Context<'_>,
        firing_id: Uuid,
        decision: GqlCronReconciliationDecision,
        evidence: String,
        prior_worker_fenced: bool,
    ) -> Result<GqlWorkflowCronReconciliationItem> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        let auth = require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_MANAGE],
            "Permission denied: workflows:manage required",
        )?;
        let actor_id = auth.human_user_id().ok_or_else(|| {
            async_graphql::Error::new("An authenticated human operator is required")
        })?;
        let outcome = crate::services::reconcile_firing(
            db,
            tenant.id,
            firing_id,
            actor_id,
            decision.into(),
            &evidence,
            prior_worker_fenced,
        )
        .await
        .map_err(|_| {
            async_graphql::Error::new(
                "Workflow cron reconciliation failed its evidence or state precondition",
            )
        })?;
        Ok(crate::WorkflowCronReconciliationItem::from(outcome).into())
    }

    async fn create_workflow(
        &self,
        ctx: &Context<'_>,
        input: GqlCreateWorkflowInput,
    ) -> Result<Uuid> {
        require_author(ctx).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        let auth = require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_CREATE],
            "Permission denied: workflows:create required",
        )?;

        let service = WorkflowService::new(db.clone());
        service
            .create(
                tenant.id,
                auth.human_user_id(),
                CreateWorkflowInput {
                    name: input.name,
                    description: input.description,
                    trigger_config: input.trigger_config,
                    webhook_slug: input.webhook_slug,
                    webhook_secret: input.webhook_secret,
                },
            )
            .await
            .map_err(super::workflow_graphql_error)
    }

    async fn update_workflow(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        input: GqlUpdateWorkflowInput,
    ) -> Result<bool> {
        require_author(ctx).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        let auth = require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_UPDATE],
            "Permission denied: workflows:update required",
        )?;

        let service = WorkflowService::new(db.clone())
            .with_extensions(ctx.data::<Arc<rustok_core::ModuleRuntimeExtensions>>()?);
        service
            .update(
                tenant.id,
                id,
                auth.human_user_id(),
                UpdateWorkflowInput {
                    name: input.name,
                    description: input.description,
                    status: input.status.map(Into::into),
                    trigger_config: input.trigger_config,
                    webhook_slug: input.webhook_slug,
                    webhook_secret: input.webhook_secret,
                },
            )
            .await
            .map_err(super::workflow_graphql_error)?;

        Ok(true)
    }

    async fn delete_workflow(&self, ctx: &Context<'_>, id: Uuid) -> Result<bool> {
        require_author(ctx).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_DELETE],
            "Permission denied: workflows:delete required",
        )?;

        let service = WorkflowService::new(db.clone());
        service
            .delete(tenant.id, id)
            .await
            .map_err(super::workflow_graphql_error)?;

        Ok(true)
    }

    async fn activate_workflow(&self, ctx: &Context<'_>, id: Uuid) -> Result<bool> {
        require_author(ctx).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        let auth = require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_UPDATE],
            "Permission denied: workflows:update required",
        )?;

        let service = WorkflowService::new(db.clone())
            .with_extensions(ctx.data::<Arc<rustok_core::ModuleRuntimeExtensions>>()?);
        service
            .update(
                tenant.id,
                id,
                auth.human_user_id(),
                UpdateWorkflowInput {
                    status: Some(WorkflowStatus::Active),
                    ..Default::default()
                },
            )
            .await
            .map_err(super::workflow_graphql_error)?;

        Ok(true)
    }

    async fn pause_workflow(&self, ctx: &Context<'_>, id: Uuid) -> Result<bool> {
        require_author(ctx).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        let auth = require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_UPDATE],
            "Permission denied: workflows:update required",
        )?;

        let service = WorkflowService::new(db.clone())
            .with_extensions(ctx.data::<Arc<rustok_core::ModuleRuntimeExtensions>>()?);
        service
            .update(
                tenant.id,
                id,
                auth.human_user_id(),
                UpdateWorkflowInput {
                    status: Some(WorkflowStatus::Paused),
                    ..Default::default()
                },
            )
            .await
            .map_err(super::workflow_graphql_error)?;

        Ok(true)
    }

    async fn trigger_workflow(
        &self,
        ctx: &Context<'_>,
        id: Uuid,
        payload: Option<Value>,
        force: Option<bool>,
    ) -> Result<Uuid> {
        require_author(ctx).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        let auth = require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_EXECUTE],
            "Permission denied: workflows:execute required",
        )?;

        WorkflowService::new(db.clone())
            .with_extensions(ctx.data::<Arc<rustok_core::ModuleRuntimeExtensions>>()?)
            .with_event_bus(
                ctx.data_opt::<rustok_core::events::TransactionalEventBus>()
                    .cloned(),
            )
            .trigger_manual(
                tenant.id,
                id,
                auth.human_user_id(),
                payload.unwrap_or_default(),
                force.unwrap_or(false),
            )
            .await
            .map_err(super::workflow_graphql_error)
    }

    async fn add_workflow_step(
        &self,
        ctx: &Context<'_>,
        workflow_id: Uuid,
        input: GqlCreateStepInput,
    ) -> Result<Uuid> {
        require_author(ctx).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_UPDATE],
            "Permission denied: workflows:update required",
        )?;

        let service = WorkflowService::new(db.clone())
            .with_extensions(ctx.data::<Arc<rustok_core::ModuleRuntimeExtensions>>()?);
        service
            .add_step(
                tenant.id,
                workflow_id,
                CreateWorkflowStepInput {
                    position: input.position,
                    step_type: input.step_type.into(),
                    config: input.config,
                    on_error: input.on_error.into(),
                    timeout_ms: input.timeout_ms,
                },
            )
            .await
            .map_err(super::workflow_graphql_error)
    }

    async fn update_workflow_step(
        &self,
        ctx: &Context<'_>,
        workflow_id: Uuid,
        step_id: Uuid,
        input: GqlUpdateStepInput,
    ) -> Result<bool> {
        require_author(ctx).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_UPDATE],
            "Permission denied: workflows:update required",
        )?;

        let service = WorkflowService::new(db.clone())
            .with_extensions(ctx.data::<Arc<rustok_core::ModuleRuntimeExtensions>>()?);
        service
            .update_step(
                tenant.id,
                workflow_id,
                step_id,
                UpdateWorkflowStepInput {
                    position: input.position,
                    step_type: input.step_type.map(Into::into),
                    config: input.config,
                    on_error: input.on_error.map(Into::into),
                    timeout_ms: input.timeout_ms,
                },
            )
            .await
            .map_err(super::workflow_graphql_error)?;

        Ok(true)
    }

    async fn delete_workflow_step(
        &self,
        ctx: &Context<'_>,
        workflow_id: Uuid,
        step_id: Uuid,
    ) -> Result<bool> {
        require_author(ctx).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_UPDATE],
            "Permission denied: workflows:update required",
        )?;

        let service = WorkflowService::new(db.clone());
        service
            .delete_step(tenant.id, workflow_id, step_id)
            .await
            .map_err(super::workflow_graphql_error)?;

        Ok(true)
    }

    async fn restore_workflow_version(
        &self,
        ctx: &Context<'_>,
        workflow_id: Uuid,
        version: i32,
    ) -> Result<bool> {
        require_author(ctx).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        let auth = require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_UPDATE],
            "Permission denied: workflows:update required",
        )?;

        let service = WorkflowService::new(db.clone())
            .with_extensions(ctx.data::<Arc<rustok_core::ModuleRuntimeExtensions>>()?);
        service
            .restore_version(tenant.id, workflow_id, version, auth.human_user_id())
            .await
            .map_err(super::workflow_graphql_error)?;

        Ok(true)
    }

    async fn signal_workflow(
        &self,
        ctx: &Context<'_>,
        execution_id: Uuid,
        step_id: Uuid,
        signal: String,
        payload: Value,
    ) -> Result<bool> {
        let (tenant, engine) = super::control_engine(ctx, Permission::WORKFLOWS_MANAGE).await?;
        engine
            .signal(tenant, execution_id, step_id, &signal, payload)
            .await
            .map_err(|_| async_graphql::Error::new("Workflow signal was rejected"))
    }

    async fn close_interrupted_workflow(
        &self,
        ctx: &Context<'_>,
        execution_id: Uuid,
        evidence: String,
        prior_worker_fenced: bool,
    ) -> Result<bool> {
        let (tenant, engine) = super::control_engine(ctx, Permission::WORKFLOWS_MANAGE).await?;
        let actor = ctx
            .data::<rustok_api::AuthContext>()?
            .human_user_id()
            .ok_or_else(|| {
                async_graphql::Error::new("An authenticated human operator is required")
            })?;
        engine
            .close_interrupted(tenant, execution_id, actor, &evidence, prior_worker_fenced)
            .await
            .map_err(|_| {
                async_graphql::Error::new(
                    "Execution review failed its evidence or state precondition",
                )
            })
    }

    async fn cancel_workflow_execution(
        &self,
        ctx: &Context<'_>,
        execution_id: Uuid,
    ) -> Result<bool> {
        let (tenant, engine) = super::control_engine(ctx, Permission::WORKFLOWS_MANAGE).await?;
        engine
            .cancel(tenant, execution_id)
            .await
            .map_err(|_| async_graphql::Error::new("Workflow cancellation was rejected"))
    }
}

async fn require_author(ctx: &Context<'_>) -> Result<()> {
    let author = ctx
        .data::<Arc<rustok_core::ModuleRuntimeExtensions>>()?
        .get::<rustok_workflow_ports::ScenarioAuthor>()
        .ok_or_else(|| async_graphql::Error::new("Scenario author unavailable"))?;
    rustok_api::graphql::require_modules_enabled(ctx, &[MODULE_SLUG, author.slug()]).await
}
