use thiserror::Error;

use crate::{ModuleArtifactError, ModuleResolutionError, TrustVerificationError};

#[derive(Debug, Error)]
pub enum ModuleInstallationError {
    #[error(transparent)]
    Artifact(#[from] ModuleArtifactError),
    #[error("invalid OCI artifact reference: {0}")]
    InvalidOciReference(String),
    #[error("artifact payload digest mismatch: expected `{expected}`, received `{actual}`")]
    PayloadDigestMismatch { expected: String, actual: String },
    #[error("artifact {kind} size `{actual}` exceeds admission limit `{limit}`")]
    ArtifactTooLarge {
        kind: &'static str,
        limit: u64,
        actual: u64,
    },
    #[error("artifact admission limits must be positive")]
    InvalidAdmissionLimits,
    #[error("artifact payload must not be empty")]
    EmptyPayload,
    #[error("artifact media type must be `{expected}`, received `{actual}`")]
    UnexpectedMediaType { expected: String, actual: String },
    #[error("registry returned `{received}` for requested artifact `{requested}`")]
    RegistryIdentityMismatch { requested: String, received: String },
    #[error("static promotion is a build-time distribution path and cannot be runtime-installed")]
    StaticPromotionRequired,
    #[error("sandbox policy grants undeclared artifact capability `{0}`")]
    UndeclaredCapability(String),
    #[error("artifact sandbox policy is invalid: {0}")]
    InvalidSandboxPolicy(String),
    #[error("artifact Rhai binding serialization failed: {0}")]
    RhaiBinding(String),
    #[error("artifact registry error: {0}")]
    Registry(String),
    #[error("artifact installation store error: {0}")]
    Store(String),
    #[error("artifact blob store error: {0}")]
    Blob(String),
    #[error("artifact blob collection could not be confirmed during {operation}: {source}")]
    BlobCollectionUnconfirmed {
        operation: &'static str,
        #[source]
        source: object_store::Error,
    },
    #[error("artifact admission outbox error: {0}")]
    Outbox(String),
    #[error("artifact operator authorization denied")]
    OperatorAuthorizationDenied,
    #[error("artifact serving approval is missing or stale")]
    ServingPolicyDenied,
    #[error("artifact admission revision conflict: {0}")]
    AdmissionRevisionConflict(String),
    #[error("admitted artifact blob `{0}` is unavailable")]
    BlobNotFound(String),
    #[error("artifact dependency lock is invalid: {0}")]
    DependencyLock(String),
    #[error(transparent)]
    DependencyResolution(#[from] ModuleResolutionError),
    #[error("artifact trust verification failed: {0}")]
    TrustVerification(#[from] TrustVerificationError),
    #[error("artifact trust verification did not admit the artifact: {0}")]
    VerificationMismatch(String),
    #[error("artifact permission registration failed: {0}")]
    PermissionRegistration(String),
}

impl From<rustok_modules_ports::OciArtifactReferenceError> for ModuleInstallationError {
    fn from(error: rustok_modules_ports::OciArtifactReferenceError) -> Self {
        Self::InvalidOciReference(error.0)
    }
}
