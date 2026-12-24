use super::*;
use crate::services::marketplace_catalog::RegistryValidationStageReportRequest;
use rustok_modules::{
    ModuleCommandContext, ModuleValidationJobEnqueueCommand, ModuleValidationStageReportCommand,
    ModuleValidationStageReportResult,
};

impl RegistryGovernanceService {
    pub async fn validate_publish_request(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
        expected_revision: i64,
        retry_rejected: bool,
    ) -> anyhow::Result<RegistryValidationQueueResult> {
        let request = self
            .authorized_publish_request_status_snapshot(
                request_id,
                authority,
                RegistryPublishRequestPermission::Manage,
                "validate",
            )
            .await?;

        let result = self
            .publication_service()
            .enqueue_validation_job(ModuleValidationJobEnqueueCommand {
                request_id: request.request.id.clone(),
                expected_revision,
                context,
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
                allow_rejected_retry: retry_rejected,
            })
            .await
            .map_err(anyhow::Error::new)?;
        if result.request_id != request.request.id {
            return Err(anyhow!(
                "Owner validation receipt request identity mismatch"
            ));
        }
        Ok(RegistryValidationQueueResult {
            request_id: result.request_id,
            slug: request.request.slug,
            version: request.request.version,
            request_status: result.request_status,
            queued: result.queued,
            validation_job_id: result.validation_job_id,
            resulting_request_revision: result.resulting_request_revision,
        })
    }

    pub async fn report_validation_stage(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        report: RegistryValidationStageReportRequest,
        context: ModuleCommandContext,
        expected_revision: i64,
    ) -> anyhow::Result<ModuleValidationStageReportResult> {
        let request = self
            .authorized_publish_request_status_snapshot(
                request_id,
                authority,
                RegistryPublishRequestPermission::Review,
                "update validation stage",
            )
            .await?;

        let result = self
            .publication_service()
            .report_validation_stage(ModuleValidationStageReportCommand {
                request_id: request.request.id.clone(),
                expected_revision,
                context,
                stage_key: report.stage,
                status: report.status.clone(),
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
                reason_code: report.reason_code,
                requeue: report.requeue,
            })
            .await
            .map_err(anyhow::Error::new)?;
        if result.request_id != request.request.id
            || result.slug != request.request.slug
            || result.version != request.request.version
        {
            return Err(anyhow!("Owner validation stage receipt identity mismatch"));
        }
        Ok(result)
    }
}
