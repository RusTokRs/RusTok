//! Scoped artifact admission, activation, rollback, tenant lifecycle, and
//! two-phase CAS blob retention control-plane services.

mod blob_gc;
mod commands;
mod error;
mod helpers;
#[cfg(any(test, feature = "test-support"))]
mod in_memory_blob_store;
mod installer;
mod locks;
mod store;
mod traits;
mod types;
mod ui_resources;

pub use blob_gc::{
    ARTIFACT_BLOB_GC_CLAIM_LEASE_SECONDS, ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS,
    ARTIFACT_BLOB_PUBLICATION_RESERVATION_LEASE_SECONDS, ArtifactAdmissionReconciler,
    ArtifactBlobGcCandidate, ArtifactBlobGcCandidateState, ArtifactBlobGcClaimOutcome,
    ArtifactBlobGcMarkOutcome, ArtifactBlobGcReport, ArtifactBlobRetentionRule,
    SeaOrmArtifactBlobRetentionPolicy, SnapshotArtifactBlobRetentionPolicy,
};
pub(crate) use commands::GovernedArtifactActivation;
pub use commands::{
    ArtifactActivationRequest, ArtifactActivationResult, ArtifactAdmissionCommand,
    ArtifactAdmissionReceiptRequest, ArtifactAdmissionReverificationCandidate,
    ArtifactAdmissionReverificationCommand, ArtifactAdmissionReverificationPage,
    ArtifactDeactivationRequest, ArtifactDeactivationResult, ArtifactMigrationCheckpointRequest,
    ArtifactMigrationRollbackMode, ArtifactRollbackRequest, ArtifactRollbackResult,
    ArtifactTenantDisableRequest, ArtifactTenantDisableResult, ArtifactTenantEnableRequest,
    ArtifactTenantEnableResult, ArtifactTenantLifecycleSnapshot, ArtifactUninstallRequest,
    ArtifactUninstallResult, TransitionRollbackRequest,
};
pub use error::ModuleInstallationError;
#[cfg(any(test, feature = "test-support"))]
pub use in_memory_blob_store::InMemoryArtifactBlobStore;
pub(crate) use installer::complete_admission_permission_registration;
pub use installer::{ArtifactAdmissionReverificationService, ModuleInstaller};
pub use locks::ArtifactSelectionGeneration;
pub(crate) use locks::{
    acquire_artifact_activation_lock, acquire_registry_release_authority_fence,
    active_predecessor_installation,
};
pub use store::{
    ArtifactDependencyReview, ArtifactDependencyReviewRequest, LegacyBlobCopyReceipt,
    PublishedArtifactDependencyReview, SeaOrmArtifactInstallationStore,
    SeaOrmArtifactSandboxPolicyResolver,
};
pub(crate) use store::{
    BlobGeneration, LegacyBlobCopyAdmission, resolve_active_many_in_transaction,
    resolve_sandbox_policy_on,
};
pub use traits::{
    ArtifactAdmissionStore, ArtifactBlobGcCandidateStore, ArtifactBlobRetentionPolicy,
    ArtifactBlobStore, ArtifactRegistry, ArtifactServingAuthorization, ArtifactServingPolicy,
    ArtifactTenantOperatorAuthorizer, DurableArtifactBlobStore,
};
pub use types::{
    ArtifactAdmissionLimits, ArtifactAdmissionReplay, ArtifactAdmissionResult,
    ArtifactAdmissionStage, ArtifactAdmissionStatus, ArtifactPayloadSource,
    ArtifactPermissionRegistrationStatus, ArtifactVerificationEvidence, InstalledModuleArtifact,
    ModuleArtifactPackage, ModuleInstallationScope, OciArtifactReference, StagedArtifactBlob,
};

pub(crate) use crate::trust::{sha256_digest, valid_digest};

#[cfg(test)]
mod tests;
