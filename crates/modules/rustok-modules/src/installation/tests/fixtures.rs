#![allow(dead_code, unused_imports)]
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{
    ArtifactPermissionRegistrationPort, ArtifactPermissionScope,
    PermissionContinuityEvaluationRequest, ReleasePermissionAdmissionRequest,
    ScopedPermissionProjectionRequest,
};
use rustok_core::MigrationSource;
use rustok_sandbox::{CapabilityGrant, CapabilityName, ExecutionPhase, SandboxPolicy};
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait, TryGetable};
use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
use serde_json::json;
use uuid::Uuid;

use super::super::*;
use crate::backend::SupportedBackend;
use crate::{
    AdmissionReverificationPolicyRevision, ArtifactInstallationResolveError, ArtifactModuleKind,
    ArtifactPayloadKind, ArtifactReleaseRef, ArtifactUiContribution, ArtifactUiContributionContent,
    ControlPlaneClock, ControlPlaneIdGenerator, ControlPlaneInfrastructure,
    ModuleArtifactDescriptor, ModuleCommandContext, ModuleDependencyLockGraph,
    TransitionCheckpointStore, TrustEvidenceKind, TrustEvidenceReference, TrustPolicyRevision,
    TrustVerificationDecision, TrustVerificationError, TrustVerificationRequest, TrustVerifier,
};

use crate::installation::types::initial_permission_registration_status;

pub(super) fn trust_evidence(digest_character: char) -> Vec<TrustEvidenceReference> {
    [
        TrustEvidenceKind::Signature,
        TrustEvidenceKind::Provenance,
        TrustEvidenceKind::Sbom,
    ]
    .into_iter()
    .map(|kind| TrustEvidenceReference {
        kind,
        reference: format!("test://verification/{}-{}", kind.as_str(), digest_character),
        digest: format!("sha256:{}", digest_character.to_string().repeat(64)),
    })
    .collect()
}

pub(super) fn receipt_retry_as_different_actor(
    context: &ModuleCommandContext,
) -> ModuleCommandContext {
    ModuleCommandContext {
        actor_id: Uuid::new_v4(),
        ..context.clone()
    }
}

pub(super) fn lifecycle_context(tenant_id: Option<Uuid>) -> ModuleCommandContext {
    ModuleCommandContext {
        actor_id: Uuid::new_v4(),
        tenant_id,
        trace_id: "test:artifact-lifecycle".to_string(),
        correlation_id: Uuid::new_v4(),
        idempotency_key: Uuid::new_v4(),
    }
}

pub(super) struct FixtureRegistry(pub(super) ModuleArtifactPackage);

pub(super) struct AllowTrustVerifier;

pub(super) struct FixedClock(pub(super) DateTime<Utc>);

impl ControlPlaneClock for FixedClock {
    fn now(&self) -> DateTime<Utc> {
        self.0.to_owned()
    }
}

pub(super) struct FixedId(pub(super) Uuid);

impl ControlPlaneIdGenerator for FixedId {
    fn new_id(&self) -> Uuid {
        self.0
    }
}

#[async_trait]
impl TrustVerifier for AllowTrustVerifier {
    async fn verify(
        &self,
        request: TrustVerificationRequest,
    ) -> Result<TrustVerificationDecision, TrustVerificationError> {
        Ok(TrustVerificationDecision {
            signer_identity: "test.signer.example".to_string(),
            trust_policy_revision: request.trust_policy_revision,
            capability_policy_revision: request.capability_policy_revision,
            signature_verified: true,
            provenance_verified: true,
            sbom_verified: true,
            license_policy_verified: true,
            vulnerability_policy_verified: true,
            evidence: trust_evidence('a'),
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum ReverificationVerifierMode {
    Unavailable,
    Reject,
    StalePolicy,
}

pub(super) struct ReverificationTrustVerifier {
    pub(super) mode: ReverificationVerifierMode,
}

#[async_trait]
impl TrustVerifier for ReverificationTrustVerifier {
    async fn verify(
        &self,
        request: TrustVerificationRequest,
    ) -> Result<TrustVerificationDecision, TrustVerificationError> {
        match self.mode {
            ReverificationVerifierMode::Unavailable => Err(TrustVerificationError::Unavailable(
                "reverification verifier must not be called".to_string(),
            )),
            ReverificationVerifierMode::Reject => Ok(TrustVerificationDecision {
                signer_identity: "test.signer.example".to_string(),
                trust_policy_revision: request.trust_policy_revision,
                capability_policy_revision: request.capability_policy_revision,
                signature_verified: false,
                provenance_verified: true,
                sbom_verified: true,
                license_policy_verified: true,
                vulnerability_policy_verified: true,
                evidence: trust_evidence('b'),
            }),
            ReverificationVerifierMode::StalePolicy => Ok(TrustVerificationDecision {
                signer_identity: "test.signer.example".to_string(),
                trust_policy_revision: request.trust_policy_revision.saturating_sub(1),
                capability_policy_revision: request.capability_policy_revision,
                signature_verified: true,
                provenance_verified: true,
                sbom_verified: true,
                license_policy_verified: true,
                vulnerability_policy_verified: true,
                evidence: trust_evidence('b'),
            }),
        }
    }
}

pub(super) fn unavailable_trust_verifier() -> Arc<dyn TrustVerifier> {
    Arc::new(ReverificationTrustVerifier {
        mode: ReverificationVerifierMode::Unavailable,
    })
}

pub(super) fn rejecting_trust_verifier() -> Arc<dyn TrustVerifier> {
    Arc::new(ReverificationTrustVerifier {
        mode: ReverificationVerifierMode::Reject,
    })
}

pub(super) fn stale_policy_trust_verifier() -> Arc<dyn TrustVerifier> {
    Arc::new(ReverificationTrustVerifier {
        mode: ReverificationVerifierMode::StalePolicy,
    })
}

pub(super) fn trust_verifier() -> Arc<dyn TrustVerifier> {
    Arc::new(AllowTrustVerifier)
}

pub(super) fn trust_policy() -> TrustPolicyRevision {
    TrustPolicyRevision {
        trust_policy_revision: 1,
        capability_policy_revision: 1,
        capability_grant_revision: 1,
    }
}

pub(super) struct AllowArtifactPermissionRegistrar;

#[async_trait]
impl ArtifactPermissionRegistrationPort for AllowArtifactPermissionRegistrar {
    async fn admit_release_permissions(
        &self,
        _request: ReleasePermissionAdmissionRequest,
    ) -> Result<(), rustok_api::PortError> {
        Ok(())
    }

    async fn project_scoped_permissions(
        &self,
        _request: ScopedPermissionProjectionRequest,
    ) -> Result<(), rustok_api::PortError> {
        Ok(())
    }

    async fn evaluate_permission_continuity(
        &self,
        request: rustok_api::PermissionContinuityEvaluationRequest,
    ) -> Result<rustok_api::ArtifactPermissionContinuityReceipt, rustok_api::PortError> {
        let fingerprint =
            rustok_api::compute_canonical_authorization_fingerprint(&request.candidate_permissions);
        Ok(rustok_api::ArtifactPermissionContinuityReceipt {
            scope: request.scope,
            predecessor_release_digest: request.predecessor_release_digest,
            candidate_release_digest: request.candidate_release_digest,
            authorization_fingerprint: fingerprint,
            rbac_epoch: request.expected_rbac_epoch,
            diff: rustok_api::ArtifactPermissionDiff::default(),
            approved: true,
            receipt_digest: "sha256:mock".to_string(),
        })
    }
}

#[derive(Clone, Default)]
pub(super) struct RecordingArtifactPermissionRegistrar {
    pub(super) admissions: Arc<Mutex<Vec<ReleasePermissionAdmissionRequest>>>,
    pub(super) projections: Arc<Mutex<Vec<ScopedPermissionProjectionRequest>>>,
}

#[async_trait]
impl ArtifactPermissionRegistrationPort for RecordingArtifactPermissionRegistrar {
    async fn admit_release_permissions(
        &self,
        request: ReleasePermissionAdmissionRequest,
    ) -> Result<(), rustok_api::PortError> {
        self.admissions
            .lock()
            .expect("registrar lock")
            .push(request);
        Ok(())
    }

    async fn project_scoped_permissions(
        &self,
        request: ScopedPermissionProjectionRequest,
    ) -> Result<(), rustok_api::PortError> {
        self.projections
            .lock()
            .expect("registrar lock")
            .push(request);
        Ok(())
    }

    async fn evaluate_permission_continuity(
        &self,
        request: rustok_api::PermissionContinuityEvaluationRequest,
    ) -> Result<rustok_api::ArtifactPermissionContinuityReceipt, rustok_api::PortError> {
        let fingerprint =
            rustok_api::compute_canonical_authorization_fingerprint(&request.candidate_permissions);
        Ok(rustok_api::ArtifactPermissionContinuityReceipt {
            scope: request.scope,
            predecessor_release_digest: request.predecessor_release_digest,
            candidate_release_digest: request.candidate_release_digest,
            authorization_fingerprint: fingerprint,
            rbac_epoch: request.expected_rbac_epoch,
            diff: rustok_api::ArtifactPermissionDiff::default(),
            approved: true,
            receipt_digest: "sha256:mock".to_string(),
        })
    }
}

pub(super) struct UnavailableArtifactPermissionRegistrar;

#[async_trait]
impl ArtifactPermissionRegistrationPort for UnavailableArtifactPermissionRegistrar {
    async fn admit_release_permissions(
        &self,
        _request: ReleasePermissionAdmissionRequest,
    ) -> Result<(), rustok_api::PortError> {
        Err(rustok_api::PortError::unavailable(
            "test.permission_registrar_unavailable",
            "permission registrar is unavailable",
        ))
    }

    async fn project_scoped_permissions(
        &self,
        _request: ScopedPermissionProjectionRequest,
    ) -> Result<(), rustok_api::PortError> {
        Err(rustok_api::PortError::unavailable(
            "test.permission_registrar_unavailable",
            "permission registrar is unavailable",
        ))
    }

    async fn evaluate_permission_continuity(
        &self,
        _request: rustok_api::PermissionContinuityEvaluationRequest,
    ) -> Result<rustok_api::ArtifactPermissionContinuityReceipt, rustok_api::PortError> {
        Err(rustok_api::PortError::unavailable(
            "test.permission_registrar_unavailable",
            "permission registrar is unavailable",
        ))
    }
}

pub(super) struct UnavailableRegistry;

#[async_trait]
impl ArtifactRegistry for UnavailableRegistry {
    async fn fetch(
        &self,
        _reference: &OciArtifactReference,
        _limits: ArtifactAdmissionLimits,
    ) -> Result<ModuleArtifactPackage, ModuleInstallationError> {
        Err(ModuleInstallationError::Registry(
            "registry is unavailable".into(),
        ))
    }
}

#[async_trait]
impl ArtifactRegistry for FixtureRegistry {
    async fn fetch(
        &self,
        _reference: &OciArtifactReference,
        _limits: ArtifactAdmissionLimits,
    ) -> Result<ModuleArtifactPackage, ModuleInstallationError> {
        Ok(self.0.clone())
    }
}

#[derive(Clone, Default)]
pub(super) struct CapturingStore(pub(super) Arc<Mutex<Vec<InstalledModuleArtifact>>>);

#[async_trait]
impl ArtifactAdmissionStore for CapturingStore {
    async fn find_admission_replay(
        &self,
        _command: &ArtifactAdmissionCommand,
        _request_digest: &str,
    ) -> Result<Option<ArtifactAdmissionReplay>, ModuleInstallationError> {
        Ok(None)
    }

    async fn mark_permission_registration_complete(
        &self,
        _installation_id: Uuid,
        _scope: &ModuleInstallationScope,
    ) -> Result<(), ModuleInstallationError> {
        Ok(())
    }

    async fn reserve_blob_publication(
        &self,
        _staged: &StagedArtifactBlob,
        _reserved_at: DateTime<Utc>,
    ) -> Result<(), ModuleInstallationError> {
        Ok(())
    }

    async fn release_blob_publication_reservation(
        &self,
        _staged: &StagedArtifactBlob,
    ) -> Result<bool, ModuleInstallationError> {
        Ok(false)
    }

    async fn commit_admission(
        &self,
        artifact: &InstalledModuleArtifact,
        _staged: &StagedArtifactBlob,
        _evidence: &ArtifactVerificationEvidence,
        _command: &ArtifactAdmissionCommand,
        _request_digest: &str,
    ) -> Result<ArtifactAdmissionResult, ModuleInstallationError> {
        self.0.lock().expect("store lock").push(artifact.clone());
        Ok(ArtifactAdmissionResult {
            installation_id: artifact.installation_id,
            created: true,
            permission_registration: initial_permission_registration_status(&artifact.descriptor),
        })
    }

    async fn referenced_blob_digests(&self) -> Result<BTreeSet<String>, ModuleInstallationError> {
        Ok(self
            .0
            .lock()
            .expect("store lock")
            .iter()
            .map(|artifact| artifact.descriptor.artifact_digest.clone())
            .collect())
    }
}

#[derive(Default)]
pub(super) struct RecoveryStoreState {
    referenced: BTreeSet<String>,
    candidates: BTreeMap<String, ArtifactBlobGcCandidate>,
    last_revisions: BTreeMap<String, u64>,
    publication_reservations: BTreeMap<Uuid, (String, DateTime<Utc>)>,
}

#[derive(Clone, Default)]
pub(super) struct RecoveryStore(pub(super) Arc<Mutex<RecoveryStoreState>>);

impl RecoveryStore {
    pub(super) fn insert_reference_without_fence(&self, digest: &str) {
        self.0
            .lock()
            .expect("store lock")
            .referenced
            .insert(digest.to_string());
    }

    pub(super) fn remove_reference(&self, digest: &str) {
        self.0.lock().expect("store lock").referenced.remove(digest);
    }
}

pub(super) struct AllowBlobDeletion;

#[async_trait]
impl ArtifactBlobRetentionPolicy for AllowBlobDeletion {
    async fn may_delete(&self, _digest: &str) -> Result<bool, ModuleInstallationError> {
        Ok(true)
    }
}

#[async_trait]
impl ArtifactAdmissionStore for RecoveryStore {
    async fn find_admission_replay(
        &self,
        _command: &ArtifactAdmissionCommand,
        _request_digest: &str,
    ) -> Result<Option<ArtifactAdmissionReplay>, ModuleInstallationError> {
        Ok(None)
    }

    async fn mark_permission_registration_complete(
        &self,
        _installation_id: Uuid,
        _scope: &ModuleInstallationScope,
    ) -> Result<(), ModuleInstallationError> {
        Ok(())
    }

    async fn reserve_blob_publication(
        &self,
        staged: &StagedArtifactBlob,
        reserved_at: DateTime<Utc>,
    ) -> Result<(), ModuleInstallationError> {
        let mut state = self.0.lock().expect("store lock");
        if state
            .candidates
            .get(&staged.digest)
            .is_some_and(|candidate| candidate.state == ArtifactBlobGcCandidateState::Deleting)
        {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "blob collection is in progress".into(),
            ));
        }
        state.publication_reservations.insert(
            staged.stage_id,
            (
                staged.digest.clone(),
                reserved_at
                    + chrono::Duration::seconds(
                        ARTIFACT_BLOB_PUBLICATION_RESERVATION_LEASE_SECONDS,
                    ),
            ),
        );
        Ok(())
    }

    async fn release_blob_publication_reservation(
        &self,
        staged: &StagedArtifactBlob,
    ) -> Result<bool, ModuleInstallationError> {
        let mut state = self.0.lock().expect("store lock");
        let matches = state
            .publication_reservations
            .get(&staged.stage_id)
            .is_some_and(|(digest, _)| digest == &staged.digest);
        if matches {
            state.publication_reservations.remove(&staged.stage_id);
        }
        Ok(matches)
    }

    async fn commit_admission(
        &self,
        artifact: &InstalledModuleArtifact,
        staged: &StagedArtifactBlob,
        _evidence: &ArtifactVerificationEvidence,
        _command: &ArtifactAdmissionCommand,
        _request_digest: &str,
    ) -> Result<ArtifactAdmissionResult, ModuleInstallationError> {
        let mut state = self.0.lock().expect("store lock");
        let has_reservation = state
            .publication_reservations
            .get(&staged.stage_id)
            .is_some_and(|(digest, _)| digest == &staged.digest);
        if !has_reservation {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "blob publication reservation is missing".into(),
            ));
        }
        state.publication_reservations.remove(&staged.stage_id);
        match state
            .candidates
            .get(&staged.digest)
            .map(|candidate| candidate.state)
        {
            Some(ArtifactBlobGcCandidateState::Marked) => {
                state.candidates.remove(&staged.digest);
            }
            Some(ArtifactBlobGcCandidateState::Deleting) => {
                return Err(ModuleInstallationError::AdmissionRevisionConflict(
                    "blob collection is in progress".into(),
                ));
            }
            None => {}
        }
        state
            .referenced
            .insert(artifact.descriptor.artifact_digest.clone());
        Ok(ArtifactAdmissionResult {
            installation_id: artifact.installation_id,
            created: true,
            permission_registration: initial_permission_registration_status(&artifact.descriptor),
        })
    }

    async fn referenced_blob_digests(&self) -> Result<BTreeSet<String>, ModuleInstallationError> {
        Ok(self.0.lock().expect("store lock").referenced.clone())
    }
}

#[async_trait]
impl ArtifactBlobGcCandidateStore for RecoveryStore {
    async fn mark_unreferenced_blob(
        &self,
        digest: &str,
        first_seen_unreferenced_at: DateTime<Utc>,
        grace_ends_at: DateTime<Utc>,
    ) -> Result<ArtifactBlobGcMarkOutcome, ModuleInstallationError> {
        let mut state = self.0.lock().expect("store lock");
        state
            .publication_reservations
            .retain(|_, (reserved_digest, expires_at)| {
                reserved_digest != digest || *expires_at > first_seen_unreferenced_at
            });
        if state.referenced.contains(digest)
            || state
                .publication_reservations
                .values()
                .any(|(reserved_digest, _)| reserved_digest == digest)
        {
            return Ok(ArtifactBlobGcMarkOutcome::Referenced);
        }
        if let Some(candidate) = state.candidates.get(digest) {
            return Ok(match candidate.state {
                ArtifactBlobGcCandidateState::Marked => {
                    ArtifactBlobGcMarkOutcome::AlreadyMarked(candidate.clone())
                }
                ArtifactBlobGcCandidateState::Deleting => {
                    ArtifactBlobGcMarkOutcome::AlreadyDeleting(candidate.clone())
                }
            });
        }
        let revision = state.last_revisions.entry(digest.to_string()).or_default();
        *revision = revision.checked_add(1).expect("fixture revision overflow");
        let candidate = ArtifactBlobGcCandidate {
            digest: digest.to_string(),
            first_seen_unreferenced_at,
            grace_ends_at,
            state: ArtifactBlobGcCandidateState::Marked,
            revision: *revision,
            delete_started_at: None,
        };
        state
            .candidates
            .insert(digest.to_string(), candidate.clone());
        Ok(ArtifactBlobGcMarkOutcome::Marked(candidate))
    }

    async fn claim_unreferenced_blob_gc(
        &self,
        digest: &str,
        now: DateTime<Utc>,
    ) -> Result<ArtifactBlobGcClaimOutcome, ModuleInstallationError> {
        let mut state = self.0.lock().expect("store lock");
        let Some(candidate) = state.candidates.get(digest).cloned() else {
            return Ok(ArtifactBlobGcClaimOutcome::Missing);
        };
        state
            .publication_reservations
            .retain(|_, (reserved_digest, expires_at)| {
                reserved_digest != digest || *expires_at > now
            });
        if state
            .publication_reservations
            .values()
            .any(|(reserved_digest, _)| reserved_digest == digest)
        {
            return Ok(ArtifactBlobGcClaimOutcome::Referenced { revoked: false });
        }
        if state.referenced.contains(digest) {
            let revoked = candidate.state == ArtifactBlobGcCandidateState::Marked
                && state.candidates.remove(digest).is_some();
            return Ok(ArtifactBlobGcClaimOutcome::Referenced { revoked });
        }
        match candidate.state {
            ArtifactBlobGcCandidateState::Marked if now < candidate.grace_ends_at => {
                return Ok(ArtifactBlobGcClaimOutcome::GraceNotElapsed(candidate));
            }
            ArtifactBlobGcCandidateState::Deleting => {
                return Ok(ArtifactBlobGcClaimOutcome::ClaimInProgress(candidate));
            }
            ArtifactBlobGcCandidateState::Marked => {}
        }
        let claimed = ArtifactBlobGcCandidate {
            state: ArtifactBlobGcCandidateState::Deleting,
            revision: candidate.revision + 1,
            delete_started_at: Some(now),
            ..candidate
        };
        state
            .last_revisions
            .insert(digest.to_string(), claimed.revision);
        state.candidates.insert(digest.to_string(), claimed.clone());
        Ok(ArtifactBlobGcClaimOutcome::Claimed(claimed))
    }

    async fn revoke_marked_blob_gc_candidate(
        &self,
        digest: &str,
    ) -> Result<bool, ModuleInstallationError> {
        let mut state = self.0.lock().expect("store lock");
        if !state.referenced.contains(digest) {
            return Ok(false);
        }
        let is_marked = state
            .candidates
            .get(digest)
            .is_some_and(|candidate| candidate.state == ArtifactBlobGcCandidateState::Marked);
        if is_marked {
            state.candidates.remove(digest);
        }
        Ok(is_marked)
    }

    async fn blob_gc_candidates(
        &self,
    ) -> Result<Vec<ArtifactBlobGcCandidate>, ModuleInstallationError> {
        Ok(self
            .0
            .lock()
            .expect("store lock")
            .candidates
            .values()
            .cloned()
            .collect())
    }

    async fn complete_blob_gc(
        &self,
        digest: &str,
        claimed_revision: u64,
    ) -> Result<bool, ModuleInstallationError> {
        let mut state = self.0.lock().expect("store lock");
        if state.referenced.contains(digest)
            || state
                .publication_reservations
                .values()
                .any(|(reserved_digest, _)| reserved_digest == digest)
        {
            return Ok(false);
        }
        let matches_claim = state.candidates.get(digest).is_some_and(|candidate| {
            candidate.state == ArtifactBlobGcCandidateState::Deleting
                && candidate.revision == claimed_revision
        });
        if matches_claim {
            state.candidates.remove(digest);
        }
        Ok(matches_claim)
    }
}

pub(super) fn package(kind: ArtifactPayloadKind) -> ModuleArtifactPackage {
    let payload = b"let result = input.value; result".to_vec();
    let digest = sha256_digest(&payload);
    ModuleArtifactPackage {
        reference: OciArtifactReference {
            registry: "registry.example".to_string(),
            repository: "modules/sample_module".to_string(),
            digest: format!("sha256:{}", "a".repeat(64)),
        },
        descriptor: ModuleArtifactDescriptor {
            schema_version: crate::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
            slug: "sample_module".to_string(),
            version: "1.0.0".to_string(),
            payload_kind: kind,
            module_kind: ArtifactModuleKind::Optional,
            runtime_abi: "rustok:module/runtime@1".to_string(),
            platform_compatibility: "^0.1".to_string(),
            required_features: Vec::new(),
            artifact_digest: digest,
            entrypoint: "main".to_string(),
            capabilities: vec![CapabilityName::new("platform.events").expect("capability")],
            bindings: Vec::new(),
            dependencies: Vec::new(),
            permissions: Vec::new(),
            schema_documents: Vec::new(),
            settings_schema_digest: None,
            data_schema_digest: None,
            localization_catalogs: Vec::new(),
            ui_contributions: Vec::new(),
            persistence_contract: None,
        },
        media_type: kind.oci_layer_media_type().to_string(),
        payload: ArtifactPayloadSource::Bytes(payload),
    }
}

pub(super) fn navigation_package(
    slug: &str,
    manifest_marker: char,
    route: &str,
) -> ModuleArtifactPackage {
    let mut package = package(ArtifactPayloadKind::Rhai);
    package.reference.repository = format!("modules/{slug}");
    package.reference.digest = format!("sha256:{}", manifest_marker.to_string().repeat(64));
    package.descriptor.slug = slug.to_string();
    let permission = format!("{slug}.ui.view");
    package.descriptor.permissions = vec![crate::ArtifactPermissionDescriptor {
        key: permission.clone(),
        localizations: vec![rustok_api::ArtifactPermissionLocalization {
            locale: "en".to_string(),
            label: "View module UI".to_string(),
            description: "Allows rendering the module UI contribution".to_string(),
        }],
    }];
    let messages = BTreeMap::from([(
        "en".to_string(),
        BTreeMap::from([(
            "navigation.title".to_string(),
            "Module settings".to_string(),
        )]),
    )]);
    let catalog = crate::ArtifactLocalizationCatalog {
        digest: crate::canonical_schema_digest(
            &serde_json::to_value(&messages).expect("localization catalog serializes"),
        ),
        messages,
    };
    package.descriptor.localization_catalogs = vec![catalog.clone()];
    package.descriptor.ui_contributions = vec![crate::ArtifactUiContribution {
        id: "navigation".to_string(),
        surface: rustok_api::ArtifactUiSurface::AdminNavigation,
        localization_digest: catalog.digest,
        permission,
        content: crate::ArtifactUiContributionContent::Navigation {
            title_key: "navigation.title".to_string(),
            route: route.to_string(),
        },
    }];
    package
}

pub(super) async fn install_admission_platform_fixture(
    db: &sea_orm::DatabaseConnection,
) -> Result<(), Box<dyn std::error::Error>> {
    crate::migrations::install_sqlite_platform_state_fixture(db).await?;
    crate::ModuleControlPlane::new(db.clone())
        .composition()
        .ensure_active_snapshot(&json!({"modules": {}}), "admission-fixture")
        .await?;
    Ok(())
}

pub(super) fn empty_dependency_lock() -> ModuleDependencyLockGraph {
    ModuleDependencyLockGraph::create(1, Vec::new()).expect("empty dependency lock")
}

pub(super) fn admission_command(
    reference: OciArtifactReference,
    scope: ModuleInstallationScope,
) -> ArtifactAdmissionCommand {
    let tenant_id = match &scope {
        ModuleInstallationScope::Platform => None,
        ModuleInstallationScope::Tenant { tenant_id } => Some(*tenant_id),
    };
    ArtifactAdmissionCommand {
        reference,
        scope,
        dependency_lock: empty_dependency_lock(),
        platform_version: env!("CARGO_PKG_VERSION").into(),
        dependency_review_digest: None,
        sandbox_policy: SandboxPolicy::default(),
        context: lifecycle_context(tenant_id),
    }
}
