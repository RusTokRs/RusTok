use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use rustok_sandbox::SandboxPolicy;

use crate::{ModuleCommandContext, ModuleDependencyLockGraph};

use super::error::ModuleInstallationError;
use super::types::{ModuleInstallationScope, OciArtifactReference};
use crate::trust::sha256_digest;

/// Requests owner-run reverification of one stored admission after a policy or
/// trust-root change. The command deliberately contains no verification
/// evidence: [`ArtifactAdmissionReverificationService`] loads the immutable
/// OCI reference and descriptor from durable storage, invokes its injected
/// [`TrustVerifier`] under the current policy revisions, and derives the
/// persisted evidence from that decision. It never changes the admitted CAS
/// digest or descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactAdmissionReverificationCommand {
    pub installation_id: Uuid,
    pub scope: ModuleInstallationScope,
    pub expected_revision: u64,
    /// Reverification is an owner control-plane write, not a worker report.
    /// It therefore carries the same authenticated command context as every
    /// other mutable admission command.
    pub context: ModuleCommandContext,
}

/// One durable admission whose stored verification evidence does not
/// reflect the current trust/capability policy revision, as surfaced by
/// [`ArtifactAdmissionReverificationService::list_stale_candidates_after`].
/// `expected_revision` is the compare-and-swap input
/// [`ArtifactAdmissionReverificationCommand`] requires; a concurrent
/// admission write simply makes the follow-up command conflict and the
/// next scan re-evaluate the row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactAdmissionReverificationCandidate {
    pub installation_id: Uuid,
    pub scope: ModuleInstallationScope,
    pub expected_revision: u64,
}

/// One bounded scan page of stale admissions. `next_cursor` is the last
/// installation ID examined (not merely the last stale candidate), so a
/// worker can continue beyond a fresh prefix or a per-pass scan budget.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactAdmissionReverificationPage {
    pub candidates: Vec<ArtifactAdmissionReverificationCandidate>,
    pub next_cursor: Option<Uuid>,
    pub has_more: bool,
}

/// Immutable command envelope for a rollback selection. The caller supplies
/// the capability-grant revision produced by owner policy evaluation for the
/// predecessor release; the command never reopens an OCI registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRollbackRequest {
    pub installation_id: Uuid,
    pub scope: ModuleInstallationScope,
    pub expected_revision: u64,
    pub context: ModuleCommandContext,
    pub reason: String,
    /// Expected current predecessor grant revision; rollback must not rewrite
    /// the predecessor's grant authority.
    pub target_capability_grant_revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactMigrationRollbackMode {
    Reversible,
    Compensating,
    Prohibited,
}

impl ArtifactMigrationRollbackMode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Reversible => "reversible",
            Self::Compensating => "compensating",
            Self::Prohibited => "prohibited",
        }
    }
}

/// Immutable command envelope for a transition-scoped rollback selection. The caller
/// supplies the active operation and, for a governed transition, the exact
/// reviewed checkpoint revision. The owner selects the retained predecessor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionRollbackRequest {
    pub operation_id: Uuid,
    /// Absent only for an activation that never created a governed checkpoint.
    pub expected_checkpoint_revision: Option<u64>,
    pub scope: ModuleInstallationScope,
    pub context: ModuleCommandContext,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRollbackResult {
    pub operation_id: Uuid,
    pub source_installation_id: Uuid,
    pub target_installation_id: Uuid,
    pub source_revision: u64,
    pub target_revision: u64,
}

/// Activates one scoped admitted artifact. The owner serializes all activation
/// changes for the same `(scope, slug)`, captures the sole current serving
/// predecessor, and retains it for a later direct rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactActivationRequest {
    pub installation_id: Uuid,
    pub scope: ModuleInstallationScope,
    pub expected_revision: u64,
    pub context: ModuleCommandContext,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactActivationResult {
    pub operation_id: Uuid,
    pub predecessor_installation_id: Option<Uuid>,
    pub installation_revision: u64,
    pub predecessor_revision: Option<u64>,
}

/// Governed-transition binding for one activation executed as the
/// serving-selection step of a durable transition checkpoint.
///
/// The checkpoint must already exist in `PreStaging` for the same
/// operation. Inside the activation transaction the owner revalidates
/// the checkpoint against the locked candidate/predecessor pair and the
/// current security epoch, records the predecessor rollout-window
/// retention holds, advances the checkpoint to `Observing`, and uses the
/// checkpoint operation as the activation operation — all atomically
/// with the selection change. Digests are descriptor payload digests
/// (`ArtifactReleaseRef::digest`), matching checkpoint semantics; OCI
/// manifest digests are read from the locked rows for retention holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GovernedArtifactActivation {
    pub operation_id: Uuid,
    pub expected_candidate_digest: String,
    pub expected_predecessor_digest: Option<String>,
    pub observation_duration: std::time::Duration,
}

/// Removes runtime bindings for one active artifact selection while preserving
/// the admitted release, immutable evidence, rollback predecessor, and data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDeactivationRequest {
    pub installation_id: Uuid,
    pub scope: ModuleInstallationScope,
    pub expected_revision: u64,
    pub context: ModuleCommandContext,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDeactivationResult {
    pub operation_id: Uuid,
    pub revision: u64,
}

/// Disables one tenant's intent for an admitted Optional artifact without
/// changing the installation, admission, runtime binding, or data state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactTenantDisableRequest {
    pub installation_id: Uuid,
    pub tenant_id: Uuid,
    pub expected_revision: u64,
    pub context: ModuleCommandContext,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactTenantDisableResult {
    pub revision: u64,
}

/// Re-enables one tenant's intent for an admitted Optional artifact without
/// changing its immutable installation, admission, runtime binding, or data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactTenantEnableRequest {
    pub installation_id: Uuid,
    pub tenant_id: Uuid,
    pub expected_revision: u64,
    pub context: ModuleCommandContext,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactTenantEnableResult {
    pub revision: u64,
}

/// Owner-issued tenant lifecycle state for one admitted Optional artifact.
///
/// `revision` is zero only when no explicit tenant intent has been persisted.
/// In that inherited state, callers must submit `expected_revision` (one) for
/// the first enable or disable command. A fresh first write commits revision
/// two, consuming that synthetic compare-and-set precondition. Once an
/// explicit intent exists, both
/// values are the same and the returned revision is the next command's CAS
/// precondition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactTenantLifecycleSnapshot {
    pub installation_id: Uuid,
    pub tenant_id: Uuid,
    pub enabled: bool,
    pub revision: u64,
    pub expected_revision: u64,
}

#[derive(Debug)]
pub(super) struct ArtifactTenantLifecycleCommand {
    pub installation_id: Uuid,
    pub tenant_id: Uuid,
    pub expected_revision: u64,
    pub context: ModuleCommandContext,
    pub reason: String,
    pub enabled: bool,
}

impl From<ArtifactTenantDisableRequest> for ArtifactTenantLifecycleCommand {
    fn from(request: ArtifactTenantDisableRequest) -> Self {
        Self {
            installation_id: request.installation_id,
            tenant_id: request.tenant_id,
            expected_revision: request.expected_revision,
            context: request.context,
            reason: request.reason,
            enabled: false,
        }
    }
}

impl From<ArtifactTenantEnableRequest> for ArtifactTenantLifecycleCommand {
    fn from(request: ArtifactTenantEnableRequest) -> Self {
        Self {
            installation_id: request.installation_id,
            tenant_id: request.tenant_id,
            expected_revision: request.expected_revision,
            context: request.context,
            reason: request.reason,
            enabled: true,
        }
    }
}

/// Removes an inactive artifact selection from one scope without deleting its
/// immutable evidence or CAS bytes. A separate retention/purge policy owns
/// physical deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactUninstallRequest {
    pub installation_id: Uuid,
    pub scope: ModuleInstallationScope,
    pub expected_revision: u64,
    pub context: ModuleCommandContext,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactUninstallResult {
    pub operation_id: Uuid,
    pub revision: u64,
}

/// Revision-guarded durable record of data migration progress for an admitted
/// artifact. The checkpoint is owner metadata; untrusted payloads never write
/// installation state directly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactMigrationCheckpointRequest {
    pub installation_id: Uuid,
    pub scope: ModuleInstallationScope,
    pub expected_revision: u64,
    pub checkpoint: Value,
    pub has_irreversible_migration: bool,
    /// Mandatory authenticated command evidence. Checkpoints are owner
    /// commands, never guest writes, even when they record a sandbox data
    /// migration.
    pub context: ModuleCommandContext,
    pub reason: String,
}

/// Immutable owner command for one artifact admission. The complete command
/// context is control-plane evidence; it is never supplied by the untrusted
/// OCI descriptor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtifactAdmissionCommand {
    pub reference: OciArtifactReference,
    pub scope: ModuleInstallationScope,
    pub dependency_lock: ModuleDependencyLockGraph,
    /// Exact host platform release used for the dependency review.
    pub platform_version: String,
    /// Owner-derived catalog proof. Required for a dependency-bearing graph.
    pub dependency_review_digest: Option<String>,
    /// Host-selected sandbox grants and limits. Descriptor declarations are
    /// validated against this policy but cannot create grants themselves.
    pub sandbox_policy: SandboxPolicy,
    pub context: ModuleCommandContext,
}

/// Exact receipt lookup for a host-confirmed published selection. This
/// command cannot supply an OCI reference and never authorizes a new write.
#[derive(Debug, Clone)]
pub struct ArtifactAdmissionReceiptRequest {
    pub scope: ModuleInstallationScope,
    pub context: ModuleCommandContext,
    pub slug: String,
    pub version: String,
    pub request_digest: String,
}

impl ArtifactAdmissionReceiptRequest {
    pub(super) fn validate(&self) -> Result<(), ModuleInstallationError> {
        if !rustok_api::is_valid_module_slug(&self.slug)
            || semver::Version::parse(&self.version).is_err()
            || !crate::trust::valid_digest(&self.request_digest)
            || self.context.validate().is_err()
            || match self.scope {
                ModuleInstallationScope::Platform => self.context.tenant_id.is_some(),
                ModuleInstallationScope::Tenant { tenant_id } => {
                    tenant_id.is_nil() || self.context.tenant_id != Some(tenant_id)
                }
            }
        {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "invalid admission receipt identity".into(),
            ));
        }
        Ok(())
    }
}

impl ArtifactAdmissionCommand {
    pub(super) fn validate(&self) -> Result<(), ModuleInstallationError> {
        self.reference.validate()?;
        self.context.validate().map_err(|error| {
            ModuleInstallationError::AdmissionRevisionConflict(format!(
                "admission requires a valid command context: {error}"
            ))
        })?;
        let scope_tenant_id = match &self.scope {
            ModuleInstallationScope::Platform => None,
            ModuleInstallationScope::Tenant { tenant_id } => Some(*tenant_id),
        };
        if self.context.tenant_id != scope_tenant_id {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "admission command context tenant does not match installation scope".into(),
            ));
        }
        self.dependency_lock
            .validate()
            .map_err(|error| ModuleInstallationError::DependencyLock(error.to_string()))?;
        semver::Version::parse(&self.platform_version).map_err(|error| {
            ModuleInstallationError::DependencyLock(format!(
                "invalid admission platform version: {error}"
            ))
        })?;
        if self
            .dependency_review_digest
            .as_deref()
            .is_some_and(|digest| !crate::trust::valid_digest(digest))
        {
            return Err(ModuleInstallationError::DependencyLock(
                "dependency review digest must be a canonical SHA-256 digest".into(),
            ));
        }
        Ok(())
    }

    /// Validate the deployment policy against the reviewed descriptor before
    /// returning a confirmation digest. Admission repeats the same check.
    pub fn validate_policy_for_descriptor(
        &self,
        descriptor: &crate::ModuleArtifactDescriptor,
    ) -> Result<(), ModuleInstallationError> {
        super::helpers::validate_sandbox_policy_for_admission(descriptor, &self.sandbox_policy)
    }

    /// Digest over only the semantic admission request, also used as the
    /// host confirmation digest over the exact selected policy and graph.
    /// The durable command
    /// identity already partitions replay by scope, actor, and idempotency
    /// key; trace/correlation context is evidence and may change on retry.
    pub fn request_digest(&self) -> Result<String, ModuleInstallationError> {
        #[derive(Serialize)]
        struct Fingerprint<'a> {
            reference: &'a OciArtifactReference,
            scope: &'a ModuleInstallationScope,
            dependency_lock: &'a ModuleDependencyLockGraph,
            #[serde(skip_serializing_if = "Option::is_none")]
            platform_version: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            dependency_review_digest: Option<&'a str>,
            sandbox_policy: &'a SandboxPolicy,
        }

        let bytes = serde_json::to_vec(&Fingerprint {
            reference: &self.reference,
            scope: &self.scope,
            dependency_lock: &self.dependency_lock,
            // An existing receipt without a review remains exactly replayable.
            // New dependency-bearing writes always require a review; the
            // review binds the platform version as part of command identity.
            platform_version: self
                .dependency_review_digest
                .as_ref()
                .map(|_| self.platform_version.as_str()),
            dependency_review_digest: self.dependency_review_digest.as_deref(),
            sandbox_policy: &self.sandbox_policy,
        })
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok(sha256_digest(&bytes))
    }
}
