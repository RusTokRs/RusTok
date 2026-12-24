use super::*;
use crate::services::marketplace_catalog::RegistryArtifactUploadResponse;
use rustok_modules::{
    ModuleAuthorSignatureEvidenceCommand, ModuleCommandContext, ModuleExternalPrebuiltStageCommand,
    ModuleExternalPrebuiltStageResult, ModuleGovernancePublishRequestStatusSnapshot,
    ModuleGovernanceRequestSnapshot, ModulePublicationArtifactOrigin,
    ModulePublishArtifactAttachCommand, ModulePublishPlatformBuildStageCommand,
    ModulePublishPlatformBuildStageResult, ModulePublishRequestChangesCommand,
    ModulePublishRequestCreateCommand, ModulePublishRequestHoldCommand,
    ModulePublishRequestPublicationCommand, ModulePublishRequestRejectCommand,
    ModulePublishRequestResumeCommand,
};

impl RegistryGovernanceService {
    pub async fn preview_author_signature_evidence(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
    ) -> anyhow::Result<ModuleGovernancePublishRequestStatusSnapshot> {
        self.authorized_publish_request_status_snapshot(
            request_id,
            authority,
            RegistryPublishRequestPermission::Manage,
            "record author-signature evidence for",
        )
        .await
    }

    /// Records author-signature evidence through the platform-authenticated
    /// mutation surface. The adapter performs an early request-management
    /// check for response shaping; the owner rechecks the same authenticated
    /// authority against the current locked binding before any replay or write.
    pub async fn record_author_signature_evidence(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        input: RegistryAuthorSignatureEvidenceInput,
    ) -> anyhow::Result<ModuleGovernancePublishRequestStatusSnapshot> {
        let request = self
            .preview_author_signature_evidence(request_id, authority)
            .await?;
        let result = self
            .publication_service()
            .record_author_signature_evidence(ModuleAuthorSignatureEvidenceCommand {
                request_id: request.request.id.clone(),
                expected_revision: request.request.revision,
                context: input.context,
                actor_can_manage_modules: authority.can_manage_modules(),
                evidence_reference: input.evidence_reference,
                signature_digest_sha256: input.signature_digest_sha256,
                signer_identity: input.signer_identity,
                policy_revision: input.policy_revision,
                actor_principal: authority.principal().to_json_value(),
            })
            .await
            .map_err(anyhow::Error::new)?;
        self.publish_request_status_snapshot_for_authority(&request.request.id, Some(authority))
            .await?
            .ok_or_else(|| anyhow!(
                "owner-recorded author-signature evidence request '{}' disappeared at revision {}",
                request.request.id,
                result.request_revision
            ))
    }

    #[tracing::instrument(
        skip(self, request, authority, context),
        fields(module_slug = %request.module.name, dry_run = %request.dry_run),
        err
    )]
    pub async fn create_publish_request(
        &self,
        request: &RegistryPublishRequest,
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
    ) -> anyhow::Result<ModuleGovernanceRequestSnapshot> {
        let command = module_publish_request_create_command(
            request,
            context,
            authority.principal().to_json_value(),
            authority.can_manage_modules(),
        )?;
        let request_id = self
            .publication_service()
            .create_publish_request(command)
            .await?;
        self.publish_request_status_snapshot_for_authority(&request_id, Some(authority))
            .await?
            .map(|snapshot| snapshot.request)
            .ok_or_else(|| anyhow!("owner-created registry publish request disappeared"))
    }

    /// Validates platform-domain request facts and returns only owner-derived
    /// warnings. HTTP schema and authentication remain controller concerns.
    pub fn publish_request_warnings(
        request: &RegistryPublishRequest,
    ) -> anyhow::Result<Vec<String>> {
        module_publish_request_create_command(
            request,
            ModuleCommandContext {
                actor_id: uuid::Uuid::nil(),
                tenant_id: None,
                trace_id: "dry-run".to_string(),
                correlation_id: uuid::Uuid::nil(),
                idempotency_key: uuid::Uuid::nil(),
            },
            serde_json::json!({}),
            false,
        )?
        .validation_warnings()
        .map_err(anyhow::Error::new)
    }

    pub async fn upload_publish_artifact(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
        artifact: RegistryArtifactUpload,
        expected_revision: i64,
    ) -> anyhow::Result<RegistryArtifactUploadResponse> {
        if artifact.bytes.len() > MODULE_PUBLISH_ARTIFACT_MAX_BYTES {
            return Err(malformed_error(format!(
                "Registry publish artifact exceeds the {} byte maximum size",
                MODULE_PUBLISH_ARTIFACT_MAX_BYTES
            )));
        }
        let checksum = hex::encode(Sha256::digest(&artifact.bytes));
        let artifact_size = i64::try_from(artifact.bytes.len())
            .map_err(|_| anyhow!("registry publish artifact size exceeds supported range"))?;
        let request = self
            .authorized_publish_request_status_snapshot(
                request_id,
                authority,
                RegistryPublishRequestPermission::Manage,
                "upload an artifact for",
            )
            .await?;
        let command = ModulePublishArtifactAttachCommand {
            request_id: request.request.id.clone(),
            expected_revision,
            context,
            actor_principal: authority.principal().to_json_value(),
            actor_can_manage_modules: authority.can_manage_modules(),
            checksum_sha256: checksum.clone(),
            artifact_size,
            content_type: artifact.content_type.clone(),
        };
        let content_type = command.content_type.clone();
        let result = self
            .publication_service()
            .upload_publish_artifact_bytes(command, self.require_storage()?, artifact.bytes)
            .await
            .map_err(anyhow::Error::new)?;
        Ok(RegistryArtifactUploadResponse {
            request_id: result.request_id,
            slug: request.request.slug,
            version: request.request.version,
            status: "submitted".into(),
            accepted: true,
            attachment_revision: result.attachment_revision,
            checksum_sha256: checksum,
            artifact_size,
            content_type,
            reuploaded_after_changes_requested: result.reuploaded_after_changes_requested,
        })
    }

    /// Transport adapter for external prebuilt staging. The owner remains the
    /// sole writer and verifies the platform command context, authenticated
    /// operator capability, and quarantine approver identity together.
    pub async fn stage_external_prebuilt(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        input: RegistryExternalPrebuiltStageInput,
    ) -> anyhow::Result<ModuleExternalPrebuiltStageResult> {
        let request = self
            .authorized_publish_request_status_snapshot(
                request_id,
                authority,
                RegistryPublishRequestPermission::Manage,
                "stage an external prebuilt artifact for",
            )
            .await?;
        self.publication_service()
            .stage_external_prebuilt(ModuleExternalPrebuiltStageCommand {
                request_id: request.request.id.clone(),
                expected_revision: request.request.revision,
                context: input.context,
                artifact_digest: input.artifact_digest,
                source_evidence: input.source_evidence,
                provenance_reference: input.provenance_reference,
                provenance_digest: input.provenance_digest,
                provenance_policy_revision: input.provenance_policy_revision,
                quarantine_review_reference: input.quarantine_review_reference,
                quarantine_policy_revision: input.quarantine_policy_revision,
                quarantine_approved_by_principal: authority.principal().to_json_value(),
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
            })
            .await
            .map_err(anyhow::Error::new)
    }

    /// Transport adapter for staging an immutable completed platform build. It
    /// receives a complete tenant command context only from the
    /// session-authenticated controller; the owner derives both
    /// request-management permission and build identity.
    pub async fn stage_platform_build(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        input: RegistryPlatformBuildStageInput,
    ) -> anyhow::Result<ModulePublishPlatformBuildStageResult> {
        let request = self
            .authorized_publish_request_status_snapshot(
                request_id,
                authority,
                RegistryPublishRequestPermission::Manage,
                "stage a platform build for",
            )
            .await?;
        self.publication_service()
            .stage_platform_build(ModulePublishPlatformBuildStageCommand {
                request_id: request.request.id.clone(),
                expected_revision: request.request.revision,
                context: input.context,
                build_request_id: input.build_request_id,
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
            })
            .await
            .map_err(anyhow::Error::new)
    }

    pub async fn approve_publish_request(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
        expected_revision: i64,
        expected_publisher_id: &str,
        override_input: (Option<&str>, Option<&str>),
    ) -> anyhow::Result<ModuleGovernancePublishRequestStatusSnapshot> {
        // The owner is the authority for approval/replay. Do not substitute a
        // new snapshot revision, publisher, or stage evidence at the host.
        self.publication_service()
            .publish_request(ModulePublishRequestPublicationCommand {
                request_id: request_id.to_string(),
                expected_revision,
                context,
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
                expected_publisher_id: expected_publisher_id.to_string(),
                reason: override_input.0.map(ToString::to_string),
                reason_code: override_input.1.map(ToString::to_string),
            })
            .await
            .map_err(anyhow::Error::new)?;
        self.publish_request_status_snapshot_for_authority(request_id, Some(authority))
            .await?
            .ok_or_else(|| anyhow!("published registry publish request disappeared"))
    }

    pub async fn reject_publish_request(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
        expected_revision: i64,
        reason: &str,
        reason_code: &str,
    ) -> anyhow::Result<ModuleGovernancePublishRequestStatusSnapshot> {
        let request = self
            .authorized_publish_request_status_snapshot(
                request_id,
                authority,
                RegistryPublishRequestPermission::Review,
                "reject",
            )
            .await?;
        let normalized_reason = normalize_required_reason(reason, "Registry publish reject")?;
        let normalized_reason_code = normalize_reason_code(
            reason_code,
            REGISTRY_REJECT_REASON_CODES,
            "Registry publish reject",
        )?;

        self.publication_service()
            .reject_publish_request(ModulePublishRequestRejectCommand {
                request_id: request.request.id.clone(),
                expected_revision,
                context,
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
                reason: normalized_reason,
                reason_code: normalized_reason_code,
            })
            .await
            .map_err(anyhow::Error::new)?;
        self.publish_request_status_snapshot_for_authority(&request.request.id, Some(authority))
            .await?
            .ok_or_else(|| anyhow!("rejected registry publish request disappeared"))
    }

    pub async fn request_changes_publish_request(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
        expected_revision: i64,
        reason: &str,
        reason_code: &str,
    ) -> anyhow::Result<ModuleGovernancePublishRequestStatusSnapshot> {
        let request = self
            .authorized_publish_request_status_snapshot(
                request_id,
                authority,
                RegistryPublishRequestPermission::Review,
                "request changes for",
            )
            .await?;
        let normalized_reason =
            normalize_required_reason(reason, "Registry publish request-changes")?;
        let normalized_reason_code = normalize_reason_code(
            reason_code,
            REGISTRY_REQUEST_CHANGES_REASON_CODES,
            "Registry publish request-changes",
        )?;
        self.publication_service()
            .request_publish_request_changes(ModulePublishRequestChangesCommand {
                request_id: request.request.id.clone(),
                expected_revision,
                context,
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
                reason: normalized_reason,
                reason_code: normalized_reason_code,
            })
            .await
            .map_err(anyhow::Error::new)?;
        self.publish_request_status_snapshot_for_authority(&request.request.id, Some(authority))
            .await?
            .ok_or_else(|| anyhow!("changed registry publish request disappeared"))
    }

    pub async fn hold_publish_request(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
        expected_revision: i64,
        reason: &str,
        reason_code: &str,
    ) -> anyhow::Result<ModuleGovernancePublishRequestStatusSnapshot> {
        let request = self
            .authorized_publish_request_status_snapshot(
                request_id,
                authority,
                RegistryPublishRequestPermission::Review,
                "hold",
            )
            .await?;
        let normalized_reason = normalize_required_reason(reason, "Registry publish hold")?;
        let normalized_reason_code = normalize_reason_code(
            reason_code,
            REGISTRY_HOLD_REASON_CODES,
            "Registry publish hold",
        )?;
        self.publication_service()
            .hold_publish_request(ModulePublishRequestHoldCommand {
                request_id: request.request.id.clone(),
                expected_revision,
                context,
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
                reason: normalized_reason,
                reason_code: normalized_reason_code,
            })
            .await
            .map_err(anyhow::Error::new)?;
        self.publish_request_status_snapshot_for_authority(&request.request.id, Some(authority))
            .await?
            .ok_or_else(|| anyhow!("held registry publish request disappeared"))
    }

    pub async fn resume_publish_request(
        &self,
        request_id: &str,
        authority: &RegistryAuthority,
        context: ModuleCommandContext,
        expected_revision: i64,
        reason: &str,
        reason_code: &str,
    ) -> anyhow::Result<ModuleGovernancePublishRequestStatusSnapshot> {
        let request = self
            .authorized_publish_request_status_snapshot(
                request_id,
                authority,
                RegistryPublishRequestPermission::Review,
                "resume",
            )
            .await?;
        let normalized_reason = normalize_required_reason(reason, "Registry publish resume")?;
        let normalized_reason_code = normalize_reason_code(
            reason_code,
            REGISTRY_RESUME_REASON_CODES,
            "Registry publish resume",
        )?;
        self.publication_service()
            .resume_publish_request(ModulePublishRequestResumeCommand {
                request_id: request.request.id.clone(),
                expected_revision,
                context,
                actor_principal: authority.principal().to_json_value(),
                actor_can_manage_modules: authority.can_manage_modules(),
                reason: normalized_reason,
                reason_code: normalized_reason_code,
            })
            .await
            .map_err(anyhow::Error::new)?;
        self.publish_request_status_snapshot_for_authority(&request.request.id, Some(authority))
            .await?
            .ok_or_else(|| anyhow!("resumed registry publish request disappeared"))
    }
}

fn module_publish_request_create_command(
    request: &RegistryPublishRequest,
    context: ModuleCommandContext,
    actor_principal: serde_json::Value,
    actor_can_manage_modules: bool,
) -> anyhow::Result<ModulePublishRequestCreateCommand> {
    Ok(ModulePublishRequestCreateCommand {
        slug: request.module.slug.clone(),
        version: request.module.version.clone(),
        crate_name: request.module.crate_name.clone(),
        default_locale: request.module.default_locale.clone(),
        ownership: request.module.ownership.clone(),
        trust_level: request.module.trust_level.clone(),
        license: request.module.license.clone(),
        entry_type: request.module.entry_type.clone(),
        artifact_origin: match request.module.artifact_origin {
            RegistryPublishArtifactOrigin::PlatformBuilt => {
                ModulePublicationArtifactOrigin::PlatformBuilt
            }
            RegistryPublishArtifactOrigin::ExternalPrebuilt => {
                ModulePublicationArtifactOrigin::ExternalPrebuilt
            }
            RegistryPublishArtifactOrigin::AlloyAuthored => {
                ModulePublicationArtifactOrigin::AlloyAuthored
            }
        },
        marketplace: serde_json::to_value(&request.module.marketplace)
            .context("failed to serialize registry publish marketplace metadata")?,
        ui_packages: serde_json::to_value(&request.module.ui_packages)
            .context("failed to serialize registry publish ui_packages metadata")?,
        name: request.module.name.clone(),
        description: request.module.description.clone(),
        context,
        actor_principal,
        actor_can_manage_modules,
    })
}
