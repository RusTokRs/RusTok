use async_graphql::{Context, Object, Result};
use rustok_api::Permission;
use rustok_api::graphql::{extract_graphql_context, require_module_enabled};
use uuid::Uuid;

use crate::WorkflowService;

use super::{MODULE_SLUG, require_workflow_permission, types::*};

#[derive(Default)]
pub struct WorkflowQuery;

#[Object]
impl WorkflowQuery {
    async fn workflow_execution_review(
        &self,
        ctx: &Context<'_>,
        execution_id: Uuid,
    ) -> Result<Option<serde_json::Value>> {
        let (tenant, engine) =
            super::control_engine(ctx, Permission::WORKFLOW_EXECUTIONS_READ).await?;
        engine
            .execution_review(tenant, execution_id)
            .await
            .map_err(|_| async_graphql::Error::new("Execution review unavailable"))
    }

    async fn workflow_pending_wait(
        &self,
        ctx: &Context<'_>,
        execution_id: Uuid,
    ) -> Result<Option<serde_json::Value>> {
        let (tenant, engine) =
            super::control_engine(ctx, Permission::WORKFLOW_EXECUTIONS_READ).await?;
        engine
            .pending_wait(tenant, execution_id)
            .await
            .map_err(|_| async_graphql::Error::new("Workflow wait is unavailable"))
    }

    async fn workflows(&self, ctx: &Context<'_>) -> Result<Vec<GqlWorkflowSummary>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;

        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_LIST],
            "Permission denied: workflows:list required",
        )?;

        let service = WorkflowService::new(db.clone());
        let workflows = service
            .list(tenant.id)
            .await
            .map_err(super::workflow_graphql_error)?;

        Ok(workflows.into_iter().map(Into::into).collect())
    }

    async fn workflow(&self, ctx: &Context<'_>, id: Uuid) -> Result<Option<GqlWorkflow>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;

        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_READ],
            "Permission denied: workflows:read required",
        )?;

        let service = WorkflowService::new(db.clone());
        match service.get(tenant.id, id).await {
            Ok(workflow) => Ok(Some(workflow.into())),
            Err(crate::WorkflowError::NotFound(_)) => Ok(None),
            Err(err) => Err(super::workflow_graphql_error(err)),
        }
    }

    async fn workflow_executions(
        &self,
        ctx: &Context<'_>,
        workflow_id: Uuid,
    ) -> Result<Vec<GqlWorkflowExecution>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;

        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOW_EXECUTIONS_LIST],
            "Permission denied: workflow_executions:list required",
        )?;

        let service = WorkflowService::new(db.clone());
        let executions = service
            .list_executions(tenant.id, workflow_id)
            .await
            .map_err(super::workflow_graphql_error)?;

        Ok(executions.into_iter().map(Into::into).collect())
    }

    async fn workflow_execution(
        &self,
        ctx: &Context<'_>,
        execution_id: Uuid,
    ) -> Result<Option<GqlWorkflowExecution>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;

        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOW_EXECUTIONS_READ],
            "Permission denied: workflow_executions:read required",
        )?;

        let service = WorkflowService::new(db.clone());
        match service.get_execution(tenant.id, execution_id).await {
            Ok(execution) => Ok(Some(execution.into())),
            Err(crate::WorkflowError::ExecutionNotFound(_)) => Ok(None),
            Err(err) => Err(super::workflow_graphql_error(err)),
        }
    }

    async fn workflow_unconfirmed_executions(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Vec<GqlWorkflowUnconfirmedExecutionItem>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOW_EXECUTIONS_LIST],
            "Permission denied: workflow_executions:list required",
        )?;
        let items = crate::services::unconfirmed_executions_for_tenant(db, tenant.id, 100)
            .await
            .map_err(|_| {
                async_graphql::Error::new("Workflow unconfirmed executions are unavailable")
            })?;
        Ok(items
            .into_iter()
            .map(crate::WorkflowUnconfirmedExecutionItem::from)
            .map(Into::into)
            .collect())
    }

    async fn workflow_cron_reconciliation(
        &self,
        ctx: &Context<'_>,
    ) -> Result<Vec<GqlWorkflowCronReconciliationItem>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;
        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOW_EXECUTIONS_LIST],
            "Permission denied: workflow_executions:list required",
        )?;
        let items = crate::services::reconciliation_required_for_tenant(db, tenant.id, 100)
            .await
            .map_err(|_| {
                async_graphql::Error::new("Workflow cron reconciliation is unavailable")
            })?;
        Ok(items
            .into_iter()
            .map(crate::WorkflowCronReconciliationItem::from)
            .map(Into::into)
            .collect())
    }

    async fn workflow_versions(
        &self,
        ctx: &Context<'_>,
        workflow_id: Uuid,
    ) -> Result<Vec<GqlWorkflowVersionSummary>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;

        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_READ],
            "Permission denied: workflows:read required",
        )?;

        let service = WorkflowService::new(db.clone());
        let versions = service
            .list_versions(tenant.id, workflow_id)
            .await
            .map_err(super::workflow_graphql_error)?;

        Ok(versions.into_iter().map(Into::into).collect())
    }

    async fn workflow_version(
        &self,
        ctx: &Context<'_>,
        workflow_id: Uuid,
        version: i32,
    ) -> Result<Option<GqlWorkflowVersionDetail>> {
        require_module_enabled(ctx, MODULE_SLUG).await?;
        let (db, tenant) = extract_graphql_context(ctx)?;

        require_workflow_permission(
            ctx,
            &[Permission::WORKFLOWS_READ],
            "Permission denied: workflows:read required",
        )?;

        let service = WorkflowService::new(db.clone());
        match service.get_version(tenant.id, workflow_id, version).await {
            Ok(version) => Ok(Some(version.into())),
            Err(
                crate::WorkflowError::NotFound(_) | crate::WorkflowError::VersionNotFound(_, _),
            ) => Ok(None),
            Err(err) => Err(super::workflow_graphql_error(err)),
        }
    }
}
