use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use rustok_api::Permission;
use rustok_api::{AuthContext, TenantContext, has_any_effective_permission};
use rustok_web::{HttpError, HttpResult};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::{
    CreateWorkflowInput, UpdateWorkflowInput, WorkflowError, WorkflowResponse, WorkflowService,
    WorkflowSummary, entities::WorkflowStatus,
};

fn map_workflow_error(
    error: WorkflowError,
    operation: &'static str,
    tenant_id: Uuid,
    workflow_id: Option<Uuid>,
) -> HttpError {
    let (status, code, message, error_kind) = match &error {
        WorkflowError::NotFound(_) => (
            StatusCode::NOT_FOUND,
            "workflow_not_found",
            "Workflow was not found",
            "workflow_not_found",
        ),
        WorkflowError::VersionNotFound(_, _) => (
            StatusCode::NOT_FOUND,
            "workflow_version_not_found",
            "Workflow version was not found",
            "version_not_found",
        ),
        WorkflowError::TemplateNotFound(_) => (
            StatusCode::NOT_FOUND,
            "workflow_template_not_found",
            "Workflow template was not found",
            "template_not_found",
        ),
        WorkflowError::StepNotFound(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "workflow_operation_failed",
            "Workflow operation could not be completed safely",
            "unexpected_step_not_found",
        ),
        WorkflowError::ExecutionNotFound(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "workflow_operation_failed",
            "Workflow operation could not be completed safely",
            "unexpected_execution_not_found",
        ),
        WorkflowError::CronReconciliationConflict(_) => (
            StatusCode::CONFLICT,
            "workflow_cron_reconciliation_conflict",
            "Workflow cron firing cannot be reconciled in its current state",
            "cron_reconciliation_conflict",
        ),
        WorkflowError::InvalidCronReconciliationEvidence => (
            StatusCode::BAD_REQUEST,
            "workflow_cron_reconciliation_evidence_invalid",
            "Workflow cron reconciliation requires valid evidence",
            "invalid_reconciliation_evidence",
        ),
        WorkflowError::WorkflowDeletionBlocked(_) => (
            StatusCode::CONFLICT,
            "workflow_deletion_blocked",
            "Workflow has running or unresolved execution history",
            "unresolved_execution_blocks_deletion",
        ),
        WorkflowError::ExecutionOutcomeUncertain(_) => (
            StatusCode::CONFLICT,
            "workflow_execution_reconciliation_required",
            "Workflow execution outcome requires operator reconciliation",
            "execution_outcome_ambiguous",
        ),
        WorkflowError::NotActive(_) => (
            StatusCode::CONFLICT,
            "workflow_state_conflict",
            "Workflow operation conflicts with the current state",
            "state_conflict",
        ),
        WorkflowError::UnknownStepType(_)
        | WorkflowError::InvalidTriggerConfig(_)
        | WorkflowError::InvalidStepConfig(_) => (
            StatusCode::BAD_REQUEST,
            "workflow_invalid",
            "Workflow request is invalid",
            "validation",
        ),
        WorkflowError::WebhookSignatureMissing
        | WorkflowError::WebhookSignatureInvalid
        | WorkflowError::WebhookSecretNotConfigured => (
            StatusCode::UNAUTHORIZED,
            "workflow_webhook_unauthorized",
            "Webhook signature verification failed",
            "webhook_unauthorized",
        ),
        WorkflowError::StepTimedOut { .. } => (
            StatusCode::GATEWAY_TIMEOUT,
            "workflow_step_timed_out",
            "Workflow step exceeded its configured execution deadline",
            "step_timeout",
        ),
        WorkflowError::StepFailed(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "workflow_execution_failed",
            "Workflow execution could not be completed safely",
            "step_failed",
        ),
        WorkflowError::Database(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "workflow_storage_unavailable",
            "Workflow storage is temporarily unavailable",
            "database",
        ),
        WorkflowError::Serialization(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "workflow_operation_failed",
            "Workflow operation could not be completed safely",
            "serialization",
        ),
    };
    tracing::error!(
        error = ?error,
        owner = "rustok_workflow.workflow_service",
        operation,
        tenant_id = %tenant_id,
        workflow_id = ?workflow_id,
        error_kind,
        public_code = code,
        status = %status,
        boundary = "workflow_http",
        "workflow operation failed"
    );
    HttpError::new(status, code, message)
}

pub async fn list(
    State(runtime): State<crate::controllers::WorkflowHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
) -> HttpResult<Json<Vec<WorkflowSummary>>> {
    super::require_request_tenant(&auth, tenant.id)?;
    ensure_workflow_permission(
        &auth,
        &[Permission::WORKFLOWS_LIST],
        "Permission denied: workflows:list required",
    )?;

    runtime.require_workflow(tenant.id).await?;
    let service = WorkflowService::new(runtime.db_clone());
    let workflows = service
        .list(tenant.id)
        .await
        .map_err(|error| map_workflow_error(error, "list", tenant.id, None))?;
    Ok(Json(workflows))
}

pub async fn get(
    State(runtime): State<crate::controllers::WorkflowHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<WorkflowResponse>> {
    super::require_request_tenant(&auth, tenant.id)?;
    ensure_workflow_permission(
        &auth,
        &[Permission::WORKFLOWS_READ],
        "Permission denied: workflows:read required",
    )?;

    runtime.require_workflow(tenant.id).await?;
    let service = WorkflowService::new(runtime.db_clone());
    let workflow = service
        .get(tenant.id, id)
        .await
        .map_err(|error| map_workflow_error(error, "get", tenant.id, Some(id)))?;
    Ok(Json(workflow))
}

pub async fn create(
    State(runtime): State<crate::controllers::WorkflowHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Json(input): Json<CreateWorkflowInput>,
) -> HttpResult<Json<serde_json::Value>> {
    super::require_request_tenant(&auth, tenant.id)?;
    ensure_workflow_permission(
        &auth,
        &[Permission::WORKFLOWS_CREATE],
        "Permission denied: workflows:create required",
    )?;

    runtime.require_author(tenant.id).await?;
    let service = WorkflowService::new(runtime.db_clone());
    let id = service
        .create(tenant.id, auth.human_user_id(), input)
        .await
        .map_err(|error| map_workflow_error(error, "create", tenant.id, None))?;
    Ok(Json(serde_json::json!({ "id": id })))
}

pub async fn update(
    State(runtime): State<crate::controllers::WorkflowHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<UpdateWorkflowInput>,
) -> HttpResult<Json<serde_json::Value>> {
    super::require_request_tenant(&auth, tenant.id)?;
    ensure_workflow_permission(
        &auth,
        &[Permission::WORKFLOWS_UPDATE],
        "Permission denied: workflows:update required",
    )?;

    runtime.require_author(tenant.id).await?;
    let service = WorkflowService::new(runtime.db_clone());
    service
        .update(tenant.id, id, auth.human_user_id(), input)
        .await
        .map_err(|error| map_workflow_error(error, "update", tenant.id, Some(id)))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn delete_workflow(
    State(runtime): State<crate::controllers::WorkflowHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<serde_json::Value>> {
    super::require_request_tenant(&auth, tenant.id)?;
    ensure_workflow_permission(
        &auth,
        &[Permission::WORKFLOWS_DELETE],
        "Permission denied: workflows:delete required",
    )?;

    runtime.require_author(tenant.id).await?;
    let service = WorkflowService::new(runtime.db_clone());
    service
        .delete(tenant.id, id)
        .await
        .map_err(|error| map_workflow_error(error, "delete", tenant.id, Some(id)))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn activate(
    State(runtime): State<crate::controllers::WorkflowHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<serde_json::Value>> {
    super::require_request_tenant(&auth, tenant.id)?;
    ensure_workflow_permission(
        &auth,
        &[Permission::WORKFLOWS_UPDATE],
        "Permission denied: workflows:update required",
    )?;

    runtime.require_author(tenant.id).await?;
    let service = WorkflowService::new(runtime.db_clone());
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
        .map_err(|error| map_workflow_error(error, "activate", tenant.id, Some(id)))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

pub async fn pause(
    State(runtime): State<crate::controllers::WorkflowHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
) -> HttpResult<Json<serde_json::Value>> {
    super::require_request_tenant(&auth, tenant.id)?;
    ensure_workflow_permission(
        &auth,
        &[Permission::WORKFLOWS_UPDATE],
        "Permission denied: workflows:update required",
    )?;

    runtime.require_author(tenant.id).await?;
    let service = WorkflowService::new(runtime.db_clone());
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
        .map_err(|error| map_workflow_error(error, "pause", tenant.id, Some(id)))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct TriggerManualInput {
    #[serde(default)]
    pub payload: Value,
    #[serde(default)]
    pub force: bool,
}

pub async fn trigger_manual(
    State(runtime): State<crate::controllers::WorkflowHttpRuntime>,
    tenant: TenantContext,
    auth: AuthContext,
    Path(id): Path<Uuid>,
    Json(input): Json<TriggerManualInput>,
) -> HttpResult<Json<serde_json::Value>> {
    super::require_request_tenant(&auth, tenant.id)?;
    ensure_workflow_permission(
        &auth,
        &[Permission::WORKFLOWS_EXECUTE],
        "Permission denied: workflows:execute required",
    )?;

    runtime.require_author(tenant.id).await?;
    let execution_id = runtime
        .execution_service()
        .trigger_manual(
            tenant.id,
            id,
            auth.human_user_id(),
            input.payload,
            input.force,
        )
        .await
        .map_err(|error| map_workflow_error(error, "trigger_manual", tenant.id, Some(id)))?;
    Ok(Json(serde_json::json!({ "execution_id": execution_id })))
}

fn ensure_workflow_permission(
    auth: &AuthContext,
    permissions: &[Permission],
    message: &str,
) -> HttpResult<()> {
    if !has_any_effective_permission(&auth.permissions, permissions) {
        return Err(HttpError::forbidden(
            "workflow_permission_denied",
            message.to_string(),
        ));
    }

    Ok(())
}
