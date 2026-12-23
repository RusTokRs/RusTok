use async_trait::async_trait;
use rustok_api::{PortCallPolicy, PortContext, PortError, PortErrorKind};
use uuid::Uuid;

use crate::{WorkflowError, WorkflowResponse, WorkflowService, WorkflowSummary};

/// Transport-neutral owner boundary for workflow read projections.
#[async_trait]
pub trait WorkflowReadPort: Send + Sync {
    async fn list_workflows(&self, context: PortContext)
    -> Result<Vec<WorkflowSummary>, PortError>;

    async fn get_workflow(
        &self,
        context: PortContext,
        workflow_id: Uuid,
    ) -> Result<WorkflowResponse, PortError>;
}

#[async_trait]
impl WorkflowReadPort for WorkflowService {
    async fn list_workflows(
        &self,
        context: PortContext,
    ) -> Result<Vec<WorkflowSummary>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = workflow_tenant_id(&context)?;
        self.list(tenant_id)
            .await
            .map_err(workflow_error_to_port_error)
    }

    async fn get_workflow(
        &self,
        context: PortContext,
        workflow_id: Uuid,
    ) -> Result<WorkflowResponse, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        if workflow_id.is_nil() {
            return Err(PortError::validation(
                "workflow.workflow_id_invalid",
                "workflow_id must not be nil",
            ));
        }
        let tenant_id = workflow_tenant_id(&context)?;
        self.get(tenant_id, workflow_id)
            .await
            .map_err(workflow_error_to_port_error)
    }
}

fn workflow_tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
    let id = Uuid::parse_str(&context.tenant_id).map_err(|_| {
        PortError::validation(
            "workflow.tenant_id_invalid",
            "workflow read port requires a UUID tenant id",
        )
    })?;
    if id.is_nil() {
        return Err(PortError::validation(
            "workflow.tenant_id_invalid",
            "workflow read port requires a non-nil tenant id",
        ));
    }
    Ok(id)
}

pub(crate) fn workflow_error_to_port_error(error: WorkflowError) -> PortError {
    match error {
        WorkflowError::NotFound(id) => PortError::new(
            PortErrorKind::NotFound,
            "workflow.not_found",
            format!("workflow not found: {id}"),
            false,
        ),
        WorkflowError::StepNotFound(id) => PortError::new(
            PortErrorKind::NotFound,
            "workflow.step_not_found",
            format!("workflow step not found: {id}"),
            false,
        ),
        WorkflowError::ExecutionNotFound(id) => PortError::new(
            PortErrorKind::NotFound,
            "workflow.execution_not_found",
            format!("workflow execution not found: {id}"),
            false,
        ),
        WorkflowError::NotActive(_) => PortError::new(
            PortErrorKind::Conflict,
            "workflow.not_active",
            "Workflow operation conflicts with the current state",
            false,
        ),
        WorkflowError::StepFailed(_) => PortError::new(
            PortErrorKind::InvariantViolation,
            "workflow.execution_failed",
            "Workflow execution could not be completed safely",
            false,
        ),
        WorkflowError::UnknownStepType(_)
        | WorkflowError::InvalidTriggerConfig(_)
        | WorkflowError::InvalidStepConfig(_) => {
            PortError::validation("workflow.validation", "Workflow request is invalid")
        }
        WorkflowError::WebhookSignatureMissing => PortError::new(
            PortErrorKind::Forbidden,
            "workflow.webhook_signature_missing",
            "webhook signature is missing",
            false,
        ),
        WorkflowError::WebhookSignatureInvalid => PortError::new(
            PortErrorKind::Forbidden,
            "workflow.webhook_signature_invalid",
            "webhook signature is invalid",
            false,
        ),
        WorkflowError::WebhookSecretNotConfigured => PortError::new(
            PortErrorKind::Unavailable,
            "workflow.webhook_secret_not_configured",
            "webhook secret is not configured",
            false,
        ),
        WorkflowError::VersionNotFound(workflow_id, version) => PortError::new(
            PortErrorKind::NotFound,
            "workflow.version_not_found",
            format!("workflow version not found: workflow_id={workflow_id}, version={version}"),
            false,
        ),
        WorkflowError::TemplateNotFound(_) => PortError::new(
            PortErrorKind::NotFound,
            "workflow.template_not_found",
            "Workflow template not found",
            false,
        ),
        WorkflowError::WorkflowDeletionBlocked(id) => PortError::new(
            PortErrorKind::Conflict,
            "workflow.deletion_blocked",
            format!("workflow has running executions and cannot be deleted: {id}"),
            false,
        ),
        WorkflowError::ExecutionOutcomeUncertain(id) => PortError::new(
            PortErrorKind::Conflict,
            "workflow.execution_outcome_uncertain",
            format!("workflow execution outcome is uncertain: {id}"),
            false,
        ),
        WorkflowError::CronReconciliationConflict(id) => PortError::new(
            PortErrorKind::Conflict,
            "workflow.cron_reconciliation_conflict",
            format!("workflow cron firing requires reconciliation: {id}"),
            false,
        ),
        WorkflowError::InvalidCronReconciliationEvidence => PortError::validation(
            "workflow.invalid_reconciliation_evidence",
            "workflow cron reconciliation evidence is missing or invalid",
        ),
        WorkflowError::StepTimedOut {
            step_id,
            timeout_ms,
        } => PortError::timeout(
            "workflow.step_timed_out",
            format!("workflow step timed out: step_id={step_id}, timeout_ms={timeout_ms}"),
        ),
        WorkflowError::Database(_) => PortError::unavailable(
            "workflow.database_unavailable",
            "Workflow storage is temporarily unavailable",
        ),
        WorkflowError::Serialization(_) => PortError::new(
            PortErrorKind::InvariantViolation,
            "workflow.serialization_failed",
            "Workflow operation could not be completed safely",
            false,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::PortActor;

    fn sample_context(tenant_id: &str) -> PortContext {
        PortContext::new(tenant_id, PortActor::system(), "en", "corr-test")
    }

    #[test]
    fn test_workflow_tenant_id_valid() {
        let tenant_id = Uuid::new_v4();
        let context = sample_context(&tenant_id.to_string());
        let parsed = workflow_tenant_id(&context).expect("valid tenant UUID");
        assert_eq!(parsed, tenant_id);
    }

    #[test]
    fn test_workflow_tenant_id_invalid() {
        let context = sample_context("invalid-uuid");
        let err = workflow_tenant_id(&context).unwrap_err();
        assert_eq!(err.code, "workflow.tenant_id_invalid");
    }

    #[test]
    fn public_ports_do_not_return_internal_storage_or_executor_text() {
        let sensitive = "private connection and payload details";
        for error in [
            WorkflowError::Database(sea_orm::DbErr::Custom(sensitive.into())),
            WorkflowError::StepFailed(sensitive.into()),
            WorkflowError::InvalidTriggerConfig(sensitive.into()),
            WorkflowError::NotActive(sensitive.into()),
        ] {
            let public = workflow_error_to_port_error(error);
            assert!(!public.message.contains(sensitive));
        }
    }

    #[test]
    fn test_workflow_error_mappings() {
        let id = Uuid::new_v4();
        let err = workflow_error_to_port_error(WorkflowError::NotFound(id));
        assert_eq!(err.kind, PortErrorKind::NotFound);
        assert_eq!(err.code, "workflow.not_found");

        let err = workflow_error_to_port_error(WorkflowError::VersionNotFound(id, 2));
        assert_eq!(err.kind, PortErrorKind::NotFound);
        assert_eq!(err.code, "workflow.version_not_found");

        let err = workflow_error_to_port_error(WorkflowError::TemplateNotFound("crm".into()));
        assert_eq!(err.kind, PortErrorKind::NotFound);
        assert_eq!(err.code, "workflow.template_not_found");

        let err = workflow_error_to_port_error(WorkflowError::NotActive("draft".into()));
        assert_eq!(err.kind, PortErrorKind::Conflict);

        let err = workflow_error_to_port_error(WorkflowError::WebhookSignatureMissing);
        assert_eq!(err.kind, PortErrorKind::Forbidden);

        let err = workflow_error_to_port_error(WorkflowError::WebhookSecretNotConfigured);
        assert_eq!(err.kind, PortErrorKind::Unavailable);
    }
}
