use anyhow::{Context, anyhow};
use rustok_modules::{
    ModuleControlPlane, ModuleGovernancePublishRequestStatusSnapshot, SeaOrmModuleGovernanceService,
};
use rustok_storage::StorageRuntime;
use sea_orm::DatabaseConnection;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::services::marketplace_catalog::{RegistryPublishArtifactOrigin, RegistryPublishRequest};
use crate::services::registry_principal::RegistryAuthority;
use thiserror::Error;

pub use rustok_modules::MODULE_PUBLISH_ARTIFACT_MAX_BYTES;
pub use rustok_modules::REGISTRY_APPROVE_OVERRIDE_REASON_CODES;
pub use rustok_modules::REGISTRY_HOLD_REASON_CODES;
pub use rustok_modules::REGISTRY_OWNER_TRANSFER_REASON_CODES;
pub use rustok_modules::REGISTRY_REJECT_REASON_CODES;
pub use rustok_modules::REGISTRY_REQUEST_CHANGES_REASON_CODES;
pub use rustok_modules::REGISTRY_RESUME_REASON_CODES;
pub use rustok_modules::REGISTRY_UNYANK_REASON_CODES;
pub use rustok_modules::REGISTRY_VALIDATION_STAGE_REASON_CODES;
pub use rustok_modules::REGISTRY_YANK_REASON_CODES;

#[cfg(feature = "mod-alloy")]
mod alloy_import;

#[cfg(feature = "mod-alloy")]
pub(crate) fn alloy_release_governance_handle(
    db: DatabaseConnection,
) -> alloy::AlloyReleaseGovernanceHandle {
    alloy::AlloyReleaseGovernanceHandle(std::sync::Arc::new(
        ModuleControlPlane::new(db).publication(),
    ))
}

#[cfg(feature = "mod-alloy")]
pub(crate) fn alloy_published_rhai_source_provider_handle(
    db: DatabaseConnection,
    storage: StorageRuntime,
) -> alloy::AlloyPublishedRhaiSourceProviderHandle {
    alloy::AlloyPublishedRhaiSourceProviderHandle(std::sync::Arc::new(
        alloy_import::ServerAlloyPublishedRhaiSourceProvider::new(db, storage),
    ))
}

#[cfg(feature = "mod-alloy")]
pub(crate) fn alloy_imported_draft_policy_provider_handle(
    db: DatabaseConnection,
) -> alloy::AlloyImportedDraftPolicyProviderHandle {
    alloy::AlloyImportedDraftPolicyProviderHandle(std::sync::Arc::new(
        alloy_import::ServerAlloyImportedDraftPolicyProvider::new(db),
    ))
}

#[derive(Debug, Error)]
pub enum RegistryGovernanceError {
    #[error("{0}")]
    Malformed(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("internal registry governance error")]
    Internal(#[source] anyhow::Error),
}

fn malformed_error(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(RegistryGovernanceError::Malformed(message.into()))
}

fn forbidden_error(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(RegistryGovernanceError::Forbidden(message.into()))
}

fn not_found_error(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(RegistryGovernanceError::NotFound(message.into()))
}

fn conflict_error(message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(RegistryGovernanceError::Conflict(message.into()))
}

#[derive(Debug, Clone)]
pub struct RegistryArtifactUpload {
    pub content_type: String,
    pub bytes: bytes::Bytes,
}

/// Host-normalized external prebuilt evidence. The server derives a complete
/// platform-scoped command context, actor, and quarantine approver from
/// authenticated authority rather than accepting them from the payload.
#[derive(Debug, Clone)]
pub struct RegistryExternalPrebuiltStageInput {
    pub expected_revision: i64,
    pub context: rustok_modules::ModuleCommandContext,
    pub artifact_digest: String,
    pub source_evidence: rustok_modules::ModuleExternalSourceEvidence,
    pub provenance_reference: String,
    pub provenance_digest: String,
    pub provenance_policy_revision: String,
    pub quarantine_review_reference: String,
    pub quarantine_policy_revision: String,
}

/// Host-normalized platform build selection. The controller derives the
/// complete tenant-scoped command context from the authenticated session,
/// preserving the build owner's tenant-RLS boundary and request evidence at
/// this cross-owner promotion point.
#[derive(Debug, Clone)]
pub struct RegistryPlatformBuildStageInput {
    pub expected_revision: i64,
    pub context: rustok_modules::ModuleCommandContext,
    pub build_request_id: Uuid,
}

/// Authenticated author-signature facts for the currently staged artifact.
/// The caller never supplies the signed artifact digest: the registry owner
/// derives it under the publish-request lock before creating immutable evidence.
#[derive(Debug, Clone)]
pub struct RegistryAuthorSignatureEvidenceInput {
    pub expected_revision: i64,
    pub context: rustok_modules::ModuleCommandContext,
    pub evidence_reference: String,
    pub signature_digest_sha256: String,
    pub signer_identity: String,
    pub policy_revision: String,
}

#[derive(Clone)]
pub struct RegistryGovernanceService {
    db: DatabaseConnection,
    storage: Option<StorageRuntime>,
}

#[derive(Debug, Clone)]
pub struct RegistryValidationQueueResult {
    pub request_id: String,
    pub slug: String,
    pub version: String,
    /// Original immutable enqueue/replay result, not current request status.
    pub request_status: String,
    pub queued: bool,
    pub validation_job_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RegistryValidationStageReportResult {
    pub status: ModuleGovernancePublishRequestStatusSnapshot,
    pub stage_status: String,
}

#[derive(Debug, Clone)]
pub struct RegistryRemoteValidationClaim {
    pub claim_id: String,
    pub request_id: String,
    pub request_revision: i64,
    pub slug: String,
    pub version: String,
    pub stage_key: String,
    pub execution_mode: String,
    pub runnable: bool,
    pub requires_manual_confirmation: bool,
    pub allowed_terminal_reason_codes: Vec<String>,
    pub suggested_pass_reason_code: Option<String>,
    pub suggested_failure_reason_code: Option<String>,
    pub suggested_blocked_reason_code: Option<String>,
    pub artifact_checksum_sha256: String,
    pub crate_name: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum RegistryPublishRequestPermission {
    Manage,
    Review,
}

pub mod publishing;
pub mod releases;
pub mod validation;

impl RegistryGovernanceService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db, storage: None }
    }

    pub fn with_storage(mut self, storage: StorageRuntime) -> Self {
        self.storage = Some(storage);
        self
    }

    pub(crate) fn release_service(&self) -> SeaOrmModuleGovernanceService {
        ModuleControlPlane::new(self.db.clone()).publication()
    }

    pub(crate) fn publication_service(&self) -> SeaOrmModuleGovernanceService {
        ModuleControlPlane::new(self.db.clone()).publication()
    }

    /// Exposes registry-owner remote lease facts to host observability without
    /// allowing the server to query validation-stage persistence directly.
    pub async fn remote_validation_runner_snapshot(
        &self,
    ) -> anyhow::Result<rustok_modules::ModuleRemoteValidationRunnerSnapshot> {
        self.publication_service()
            .remote_validation_runner_snapshot()
            .await
            .map_err(anyhow::Error::new)
    }

    fn require_storage(&self) -> anyhow::Result<&StorageRuntime> {
        self.storage
            .as_ref()
            .ok_or_else(|| anyhow!("StorageRuntime is required for registry artifact operations"))
    }
}

fn authority_actor(authority: &RegistryAuthority) -> &str {
    authority.principal().label()
}

pub(crate) fn normalize_reason_code(
    reason_code: &str,
    allowed: &[&str],
    action_label: &str,
) -> anyhow::Result<String> {
    let normalized = reason_code.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return Err(malformed_error(format!(
            "{action_label} requires a non-empty reason_code"
        )));
    }
    if !allowed
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(&normalized))
    {
        return Err(malformed_error(format!(
            "{} reason_code '{}' is not supported; expected one of {}",
            action_label,
            reason_code.trim(),
            allowed.join(", ")
        )));
    }
    Ok(normalized)
}

pub(crate) fn normalize_required_reason(
    reason: &str,
    action_label: &str,
) -> anyhow::Result<String> {
    let normalized = reason.trim();
    if normalized.is_empty() {
        return Err(malformed_error(format!(
            "{action_label} requires a non-empty reason"
        )));
    }
    Ok(normalized.to_string())
}
