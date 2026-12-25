use chrono::Utc;
use std::sync::Arc;
use uuid::Uuid;

use rustok_api::{
    ArtifactPermissionRegistration, ArtifactPermissionRegistrationPort, ArtifactPermissionScope,
    ReleasePermissionAdmissionRequest, ScopedPermissionProjectionRequest,
};

use crate::{
    AdmissionReverificationPolicyRevision, ArtifactPayloadKind, ControlPlaneInfrastructure,
    ModuleArtifactDescriptor, TrustPolicyRevision, TrustVerificationRequest, TrustVerifier,
};

use super::commands::{
    ArtifactAdmissionCommand, ArtifactAdmissionReverificationCandidate,
    ArtifactAdmissionReverificationCommand, ArtifactAdmissionReverificationPage,
};
use super::error::ModuleInstallationError;
use super::helpers::validate_sandbox_policy_for_admission;
use super::store::{
    SeaOrmArtifactInstallationStore, admission_reverification_request_digest,
    validate_admission_reverification,
};
use super::traits::{ArtifactAdmissionStore, ArtifactRegistry, DurableArtifactBlobStore};
use super::types::{
    ArtifactAdmissionLimits, ArtifactAdmissionReplay, ArtifactAdmissionResult,
    ArtifactPayloadSource, ArtifactPermissionRegistrationStatus, ArtifactVerificationEvidence,
    InstalledModuleArtifact, ModuleArtifactPackage, ModuleInstallationScope, StagedArtifactBlob,
};

/// Coordinates immutable OCI resolution and durable admission. The concrete OCI
/// client and database adapter are host infrastructure; this module owns the
/// identity, validation and lifecycle boundary.
pub struct ModuleInstaller<R, S, B, P> {
    registry: R,
    admission: ArtifactAdmissionService<S, B>,
    verifier: Arc<dyn TrustVerifier>,
    permission_registrar: P,
    trust_policy: TrustPolicyRevision,
    limits: ArtifactAdmissionLimits,
    infrastructure: ControlPlaneInfrastructure,
}

/// Owner-owned admission entrypoint. Infrastructure supplies the durable CAS
/// and transactional metadata/outbox adapters; this service owns their order.
struct ArtifactAdmissionService<S, B> {
    store: S,
    blobs: B,
}

impl<S, B> ArtifactAdmissionService<S, B>
where
    S: ArtifactAdmissionStore,
    B: DurableArtifactBlobStore,
{
    fn new(store: S, blobs: B) -> Self {
        Self { store, blobs }
    }

    async fn find_admission_replay(
        &self,
        command: &ArtifactAdmissionCommand,
        request_digest: &str,
    ) -> Result<Option<ArtifactAdmissionReplay>, ModuleInstallationError> {
        self.store
            .find_admission_replay(command, request_digest)
            .await
    }

    async fn mark_permission_registration_complete(
        &self,
        installation_id: Uuid,
        scope: &ModuleInstallationScope,
    ) -> Result<(), ModuleInstallationError> {
        self.store
            .mark_permission_registration_complete(installation_id, scope)
            .await
    }

    async fn admit(
        &self,
        artifact: &InstalledModuleArtifact,
        media_type: &str,
        payload: &[u8],
        evidence: &ArtifactVerificationEvidence,
        command: &ArtifactAdmissionCommand,
        request_digest: &str,
    ) -> Result<ArtifactAdmissionResult, ModuleInstallationError> {
        artifact.validate_dependency_lock()?;
        let staged = self
            .blobs
            .stage(&artifact.descriptor.artifact_digest, media_type, payload)
            .await?;
        self.publish_and_commit_reserved(artifact, &staged, evidence, command, request_digest)
            .await
    }

    async fn admit_file(
        &self,
        artifact: &InstalledModuleArtifact,
        media_type: &str,
        source: &std::path::Path,
        evidence: &ArtifactVerificationEvidence,
        command: &ArtifactAdmissionCommand,
        request_digest: &str,
    ) -> Result<ArtifactAdmissionResult, ModuleInstallationError> {
        artifact.validate_dependency_lock()?;
        let staged = self
            .blobs
            .stage_file(&artifact.descriptor.artifact_digest, media_type, source)
            .await?;
        self.publish_and_commit_reserved(artifact, &staged, evidence, command, request_digest)
            .await
    }

    async fn publish_and_commit_reserved(
        &self,
        artifact: &InstalledModuleArtifact,
        staged: &StagedArtifactBlob,
        evidence: &ArtifactVerificationEvidence,
        command: &ArtifactAdmissionCommand,
        request_digest: &str,
    ) -> Result<ArtifactAdmissionResult, ModuleInstallationError> {
        if let Err(error) = self
            .store
            .reserve_blob_publication(staged, Utc::now())
            .await
        {
            self.blobs.discard_best_effort(staged).await;
            return Err(error);
        }
        if let Err(error) = self.blobs.publish(staged).await {
            self.blobs.discard_best_effort(staged).await;
            self.release_publication_reservation_best_effort(staged)
                .await;
            return Err(error);
        }
        match self
            .store
            .commit_admission(artifact, staged, evidence, command, request_digest)
            .await
        {
            Ok(result) => Ok(result),
            Err(error) => {
                self.release_publication_reservation_best_effort(staged)
                    .await;
                Err(error)
            }
        }
    }

    async fn release_publication_reservation_best_effort(&self, staged: &StagedArtifactBlob) {
        // The caller is already returning the publish/commit failure. A
        // failed release is bounded by the reservation lease and must not
        // replace that primary error.
        if let Err(error) = self
            .store
            .release_blob_publication_reservation(staged)
            .await
        {
            tracing::warn!(
                digest = %staged.digest,
                error = %error,
                "Failed best-effort release of blob publication reservation"
            );
        }
    }
}

/// Owner-run admission reverification after a trust-root or policy change.
///
/// The service is constructed with the isolated verifier and the policy
/// revisions currently selected by the control plane. A command can identify
/// only a stored installation and expected revision; it cannot submit
/// replacement evidence. Durable replay is resolved before verifier work. A
/// decision evaluated under exactly the current policy revisions persists as
/// `admitted` or `failed`; a stale-policy or signer-less decision is rejected
/// without replacing the stored evidence.
#[derive(Clone)]
pub struct ArtifactAdmissionReverificationService {
    store: SeaOrmArtifactInstallationStore,
    verifier: Arc<dyn TrustVerifier>,
    trust_policy: AdmissionReverificationPolicyRevision,
}

impl ArtifactAdmissionReverificationService {
    pub fn new(
        store: SeaOrmArtifactInstallationStore,
        verifier: Arc<dyn TrustVerifier>,
        trust_policy: AdmissionReverificationPolicyRevision,
    ) -> Self {
        Self {
            store,
            verifier,
            trust_policy,
        }
    }

    /// Lists the first bounded page of admissions whose evidence predates
    /// this service's trust/capability policy revisions. The maintenance worker
    /// should use `list_stale_candidates_after` to retain scan progress.
    pub async fn list_stale_candidates(
        &self,
        limit: u32,
    ) -> Result<Vec<ArtifactAdmissionReverificationCandidate>, ModuleInstallationError> {
        Ok(self
            .list_stale_candidates_after(None, limit)
            .await?
            .candidates)
    }

    /// Returns stale candidates plus an exclusive cursor after the last row
    /// examined. A page can contain no stale candidates and still have more
    /// rows to scan when the per-pass examination budget is exhausted.
    pub async fn list_stale_candidates_after(
        &self,
        after: Option<Uuid>,
        limit: u32,
    ) -> Result<ArtifactAdmissionReverificationPage, ModuleInstallationError> {
        self.store
            .list_stale_admission_reverification_candidates_after(&self.trust_policy, after, limit)
            .await
    }

    pub async fn reverify_admission(
        &self,
        request: ArtifactAdmissionReverificationCommand,
    ) -> Result<u64, ModuleInstallationError> {
        validate_admission_reverification(&request, &self.trust_policy)?;
        let resulting_revision = request.expected_revision.checked_add(1).ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "resulting revision exceeds database integer range".into(),
            )
        })?;
        if i64::try_from(resulting_revision).is_err() {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "resulting revision exceeds database integer range".into(),
            ));
        }
        let request_digest = admission_reverification_request_digest(&request, &self.trust_policy)?;
        if let Some(revision) = self
            .store
            .find_admission_reverification_replay(&request, &request_digest, resulting_revision)
            .await?
        {
            return Ok(revision);
        }

        let target = self
            .store
            .load_admission_reverification_target(&request)
            .await?;
        let verification_request = TrustVerificationRequest {
            reference: target.reference.clone(),
            descriptor: target.descriptor.clone(),
            trust_policy_revision: self.trust_policy.trust_policy_revision,
            capability_policy_revision: self.trust_policy.capability_policy_revision,
            expected_alloy_workspace_provenance: None,
        };
        let decision = self
            .verifier
            .verify(verification_request.clone())
            .await
            .map_err(ModuleInstallationError::TrustVerification)?;
        if decision.trust_policy_revision != verification_request.trust_policy_revision
            || decision.capability_policy_revision
                != verification_request.capability_policy_revision
        {
            return Err(ModuleInstallationError::VerificationMismatch(
                "verification decision was not produced under the current policy revisions".into(),
            ));
        }
        if decision.signer_identity.trim().is_empty() {
            return Err(ModuleInstallationError::VerificationMismatch(
                "verification decision does not identify its signer".into(),
            ));
        }
        let admitted = decision.admitted_for(&verification_request);
        let evidence = ArtifactVerificationEvidence::from_decision_parts(
            &target.reference,
            &target.descriptor,
            &target.media_type,
            decision,
            self.store.infrastructure_now(),
        );
        self.store
            .persist_admission_reverification(
                &request,
                &target,
                &evidence,
                admitted,
                &request_digest,
            )
            .await
    }
}

impl<R, S, B, P> ModuleInstaller<R, S, B, P>
where
    R: ArtifactRegistry,
    S: ArtifactAdmissionStore,
    B: DurableArtifactBlobStore,
    P: ArtifactPermissionRegistrationPort,
{
    pub(crate) fn new(
        registry: R,
        store: S,
        blobs: B,
        verifier: Arc<dyn TrustVerifier>,
        trust_policy: TrustPolicyRevision,
        permission_registrar: P,
    ) -> Self {
        Self {
            registry,
            admission: ArtifactAdmissionService::new(store, blobs),
            verifier,
            permission_registrar,
            trust_policy,
            limits: ArtifactAdmissionLimits::default(),
            infrastructure: ControlPlaneInfrastructure::default(),
        }
    }

    pub fn with_infrastructure(mut self, infrastructure: ControlPlaneInfrastructure) -> Self {
        self.infrastructure = infrastructure;
        self
    }

    pub fn with_admission_limits(mut self, limits: ArtifactAdmissionLimits) -> Self {
        self.limits = limits;
        self
    }

    pub async fn admit(
        &self,
        command: ArtifactAdmissionCommand,
    ) -> Result<ArtifactAdmissionResult, ModuleInstallationError> {
        command.validate()?;
        let request_digest = command.request_digest()?;
        if let Some(replay) = self
            .admission
            .find_admission_replay(&command, &request_digest)
            .await?
        {
            return Ok(self
                .complete_permission_registration(replay.result, &command.scope, &replay.descriptor)
                .await);
        }
        if !command.dependency_lock.nodes.is_empty() && command.dependency_review_digest.is_none() {
            return Err(ModuleInstallationError::DependencyLock(
                "new dependency-bearing admission requires an exact owner review digest".into(),
            ));
        }
        if command.platform_version != env!("CARGO_PKG_VERSION") {
            return Err(ModuleInstallationError::DependencyLock(
                "admission platform version does not match the compiled platform".into(),
            ));
        }
        let reference = command.reference.clone();
        let package = self.registry.fetch(&reference, self.limits).await?;
        let temporary_payload_path = match &package.payload {
            ArtifactPayloadSource::TemporaryFile(path) => Some(path.clone()),
            ArtifactPayloadSource::Bytes(_) => None,
        };
        let result = self
            .admit_fetched_package(command, request_digest, package)
            .await;
        if let Some(path) = temporary_payload_path {
            crate::remove_staged_file_best_effort(&path).await;
        }
        result
    }

    async fn admit_fetched_package(
        &self,
        command: ArtifactAdmissionCommand,
        request_digest: String,
        package: ModuleArtifactPackage,
    ) -> Result<ArtifactAdmissionResult, ModuleInstallationError> {
        if package.reference != command.reference {
            return Err(ModuleInstallationError::RegistryIdentityMismatch {
                requested: command.reference.canonical(),
                received: package.reference.canonical(),
            });
        }
        package.verify(self.limits).await?;
        if package.descriptor.payload_kind == ArtifactPayloadKind::StaticPromoted {
            return Err(ModuleInstallationError::StaticPromotionRequired);
        }
        super::store::validate_platform_compatibility(
            &package.descriptor,
            &command.platform_version,
        )?;
        validate_sandbox_policy_for_admission(&package.descriptor, &command.sandbox_policy)?;
        if self.trust_policy.trust_policy_revision == 0
            || self.trust_policy.capability_policy_revision == 0
            || self.trust_policy.capability_grant_revision == 0
        {
            return Err(ModuleInstallationError::VerificationMismatch(
                "admission requires positive owner policy and grant revisions".into(),
            ));
        }
        let verification_request = TrustVerificationRequest {
            reference: package.reference.clone(),
            descriptor: package.descriptor.clone(),
            trust_policy_revision: self.trust_policy.trust_policy_revision,
            capability_policy_revision: self.trust_policy.capability_policy_revision,
            expected_alloy_workspace_provenance: None,
        };
        let decision = self
            .verifier
            .verify(verification_request.clone())
            .await
            .map_err(ModuleInstallationError::TrustVerification)?;
        if decision.signer_identity.trim().is_empty()
            || !decision.admitted_for(&verification_request)
        {
            return Err(ModuleInstallationError::VerificationMismatch(
                "verification decision lacks a signer or is not admitted for the requested policy revisions".into(),
            ));
        }
        let release = package.release_ref();
        let installed_at = self.infrastructure.now();
        let artifact = InstalledModuleArtifact {
            installation_id: self.infrastructure.new_id(),
            data_owner_id: self.infrastructure.new_id(),
            namespace_instance_id: package
                .descriptor
                .persistence_contract
                .as_ref()
                .map(|_| self.infrastructure.new_id()),
            secret_instance_id: package
                .descriptor
                .capabilities
                .iter()
                .any(|capability| capability.as_str() == "platform.secrets")
                .then(|| self.infrastructure.new_id()),
            settings_instance_id: self.infrastructure.new_id(),
            scope: command.scope.clone(),
            reference: package.reference,
            release,
            descriptor: package.descriptor,
            payload_media_type: package.media_type.clone(),
            dependency_lock: command.dependency_lock.clone(),
            capability_grant_revision: self.trust_policy.capability_grant_revision,
            installed_at,
        };
        let evidence = ArtifactVerificationEvidence::from_decision(
            &artifact,
            &package.media_type,
            decision,
            installed_at,
        );
        let result = match package.payload {
            ArtifactPayloadSource::Bytes(payload) => {
                self.admission
                    .admit(
                        &artifact,
                        &package.media_type,
                        &payload,
                        &evidence,
                        &command,
                        &request_digest,
                    )
                    .await?
            }
            ArtifactPayloadSource::TemporaryFile(path) => {
                let result = self
                    .admission
                    .admit_file(
                        &artifact,
                        &package.media_type,
                        &path,
                        &evidence,
                        &command,
                        &request_digest,
                    )
                    .await;
                crate::remove_staged_file_best_effort(&path).await;
                result?
            }
        };
        Ok(self
            .complete_permission_registration(result, &command.scope, &artifact.descriptor)
            .await)
    }

    async fn complete_permission_registration(
        &self,
        mut result: ArtifactAdmissionResult,
        scope: &ModuleInstallationScope,
        descriptor: &ModuleArtifactDescriptor,
    ) -> ArtifactAdmissionResult {
        if result.permission_registration == ArtifactPermissionRegistrationStatus::Registered {
            return result;
        }
        // An empty descriptor has no grants to project, but still needs a
        // release completeness witness before it can participate in continuity.
        // Legacy NotRequired is not evidence that this witness exists.
        if self
            .register_admitted_permissions(result.installation_id, scope, descriptor)
            .await
            .is_ok()
            && self
                .admission
                .mark_permission_registration_complete(result.installation_id, scope)
                .await
                .is_ok()
        {
            result.permission_registration = ArtifactPermissionRegistrationStatus::Registered;
        }
        result
    }

    async fn register_admitted_permissions(
        &self,
        installation_id: Uuid,
        scope: &ModuleInstallationScope,
        descriptor: &ModuleArtifactDescriptor,
    ) -> Result<(), ModuleInstallationError> {
        let scope = match scope {
            ModuleInstallationScope::Platform => ArtifactPermissionScope::Platform,
            ModuleInstallationScope::Tenant { tenant_id } => ArtifactPermissionScope::Tenant {
                tenant_id: *tenant_id,
            },
        };
        self.permission_registrar
            .admit_release_permissions(ReleasePermissionAdmissionRequest {
                module_slug: descriptor.slug.clone(),
                release_digest: descriptor.artifact_digest.clone(),
                permissions: descriptor
                    .permissions
                    .iter()
                    .map(|permission| ArtifactPermissionRegistration {
                        key: permission.key.clone(),
                        localizations: permission.localizations.clone(),
                    })
                    .collect(),
            })
            .await
            .map_err(|error| {
                ModuleInstallationError::PermissionRegistration(format!(
                    "{}: {}",
                    error.code, error.message
                ))
            })?;

        self.permission_registrar
            .project_scoped_permissions(ScopedPermissionProjectionRequest {
                scope,
                installation_id,
                module_slug: descriptor.slug.clone(),
                release_digest: descriptor.artifact_digest.clone(),
            })
            .await
            .map_err(|error| {
                ModuleInstallationError::PermissionRegistration(format!(
                    "{}: {}",
                    error.code, error.message
                ))
            })
    }
}
