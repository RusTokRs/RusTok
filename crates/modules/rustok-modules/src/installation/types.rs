use chrono::{DateTime, Utc};
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::PathBuf;
use uuid::Uuid;

use rustok_sandbox::{
    RhaiBindingInput, SandboxContext, SandboxPayload, SandboxPolicy, SandboxRequest, SandboxSubject,
};

use crate::{
    ArtifactPayloadKind, ArtifactReleaseRef, ModuleArtifactDescriptor, ModuleCommandContext,
    ModuleDependencyLockGraph, TrustEvidenceReference, TrustVerificationDecision,
};
use rustok_modules_ports::parse_module_version_requirement;

use super::error::ModuleInstallationError;
use super::helpers::{expected_media_types_for, valid_media_type_for, valid_repository_segment};
use crate::trust::{sha256_digest, valid_digest};

/// Hard bounds applied before an artifact enters the admission pipeline. The
/// registry adapter must use them before downloading an OCI layer; the package
/// verification repeats them against the received bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactAdmissionLimits {
    pub max_descriptor_bytes: u64,
    pub max_payload_bytes: u64,
}

impl Default for ArtifactAdmissionLimits {
    fn default() -> Self {
        Self {
            max_descriptor_bytes: 256 * 1024,
            max_payload_bytes: 64 * 1024 * 1024,
        }
    }
}

impl ArtifactAdmissionLimits {
    /// Builds validated admission limits. Zero is never an "unbounded" or
    /// "disabled" sentinel for these limits: both bounds must admit at least
    /// one byte, and callers that construct the public fields directly are
    /// still checked by every owner boundary through [`Self::validate`].
    pub fn new(
        max_descriptor_bytes: u64,
        max_payload_bytes: u64,
    ) -> Result<Self, ModuleInstallationError> {
        let limits = Self {
            max_descriptor_bytes,
            max_payload_bytes,
        };
        limits.validate()?;
        Ok(limits)
    }

    pub fn validate(&self) -> Result<(), ModuleInstallationError> {
        if self.max_descriptor_bytes == 0 || self.max_payload_bytes == 0 {
            return Err(ModuleInstallationError::InvalidAdmissionLimits);
        }
        Ok(())
    }

    pub fn validate_descriptor_size(&self, actual: u64) -> Result<(), ModuleInstallationError> {
        self.validate()?;
        if actual > self.max_descriptor_bytes {
            return Err(ModuleInstallationError::ArtifactTooLarge {
                kind: "descriptor",
                limit: self.max_descriptor_bytes,
                actual,
            });
        }
        Ok(())
    }

    pub fn validate_payload_size(&self, actual: u64) -> Result<(), ModuleInstallationError> {
        self.validate()?;
        if actual > self.max_payload_bytes {
            return Err(ModuleInstallationError::ArtifactTooLarge {
                kind: "payload",
                limit: self.max_payload_bytes,
                actual,
            });
        }
        Ok(())
    }
}

/// A digest-pinned OCI manifest location. Tags are deliberately not part of the
/// install contract: an installation is always reproducible from an immutable
/// manifest digest. The executable layer digest remains in the descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OciArtifactReference {
    pub registry: String,
    pub repository: String,
    pub digest: String,
}

impl OciArtifactReference {
    pub fn validate_registry_host(registry: &str) -> Result<(), ModuleInstallationError> {
        if registry.is_empty()
            || registry.len() > 253
            || registry.contains(['/', '@', '?', '#', '\\', '%'])
            || registry
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
            || !url::Url::parse(&format!("https://{}/", registry)).is_ok_and(|url| {
                url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
        {
            return Err(ModuleInstallationError::InvalidOciReference(
                "registry must be a non-empty OCI host".to_string(),
            ));
        }
        Ok(())
    }

    fn validate_repository_path(repository: &str) -> Result<(), ModuleInstallationError> {
        if repository.trim().is_empty()
            || repository.starts_with('/')
            || repository.ends_with('/')
            || repository
                .split('/')
                .any(|segment| segment.is_empty() || !valid_repository_segment(segment))
        {
            return Err(ModuleInstallationError::InvalidOciReference(
                "repository must be lowercase slash-separated OCI path segments".to_string(),
            ));
        }
        Ok(())
    }

    /// Trust and signing selectors must share an exact canonical OCI identity,
    /// never a different textual alias of the same registry or repository.
    pub fn validate_canonical_repository(
        registry: &str,
        repository: &str,
    ) -> Result<(), ModuleInstallationError> {
        Self::validate_registry_host(registry)?;
        Self::validate_repository_path(repository)?;
        let invalid = || {
            ModuleInstallationError::InvalidOciReference(
                "trust registry/repository must use explicit canonical OCI identity".into(),
            )
        };
        let url = url::Url::parse(&format!("https://{registry}/")).map_err(|_| invalid())?;
        let host = url.host_str().ok_or_else(invalid)?;
        let canonical = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        if canonical != registry
            || !registry
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".:-[]".contains(&byte))
            || url.port() == Some(0)
            || host.ends_with('.')
            || host.starts_with('-')
            || !(host.contains('.') || host.contains(':') || url.port().is_some())
            || matches!(host, "index.docker.io" | "registry-1.docker.io")
            || (host == "docker.io" && !repository.contains('/'))
            || repository.len() > 512
            || repository
                .split('/')
                .any(|segment| !canonical_oci_repository_segment(segment))
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), ModuleInstallationError> {
        Self::validate_registry_host(&self.registry)?;
        Self::validate_repository_path(&self.repository)?;
        if !valid_digest(&self.digest) {
            return Err(ModuleInstallationError::InvalidOciReference(
                "digest must be a sha256 digest".to_string(),
            ));
        }
        Ok(())
    }

    pub fn canonical(&self) -> String {
        format!("{}/{}@{}", self.registry, self.repository, self.digest)
    }
}

// Distribution repository components are alphanumeric runs separated by
// one dot, one or two underscores, or one or more hyphens.
fn canonical_oci_repository_segment(segment: &str) -> bool {
    let mut bytes = segment.bytes().peekable();
    if !bytes.peek().is_some_and(u8::is_ascii_alphanumeric) {
        return false;
    }
    while let Some(byte) = bytes.next() {
        if byte.is_ascii_alphanumeric() {
            continue;
        }
        let mut count = 1;
        while bytes.next_if_eq(&byte).is_some() {
            count += 1;
        }
        if !matches!((byte, count), (b'.', 1) | (b'_', 1 | 2) | (b'-', _))
            || !bytes.peek().is_some_and(u8::is_ascii_alphanumeric)
        {
            return false;
        }
    }
    true
}

/// Payload source resolved from an immutable OCI manifest. A temporary file
/// has already passed bounded streaming digest verification and is owned by
/// the package until admission consumes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ArtifactPayloadSource {
    Bytes(Vec<u8>),
    TemporaryFile(PathBuf),
}

/// Payload resolved from an OCI artifact manifest after layer selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleArtifactPackage {
    pub reference: OciArtifactReference,
    pub descriptor: ModuleArtifactDescriptor,
    pub media_type: String,
    pub payload: ArtifactPayloadSource,
}

impl ModuleArtifactPackage {
    /// Verifies artifact identity before it can enter a tenant or platform runtime.
    pub async fn verify(
        &self,
        limits: ArtifactAdmissionLimits,
    ) -> Result<(), ModuleInstallationError> {
        limits.validate()?;
        self.reference.validate()?;
        self.descriptor.validate()?;
        let (size, actual_digest) = match &self.payload {
            ArtifactPayloadSource::Bytes(bytes) => (bytes.len() as u64, sha256_digest(bytes)),
            ArtifactPayloadSource::TemporaryFile(path) => sha256_file(path).await?,
        };
        if size == 0 {
            return Err(ModuleInstallationError::EmptyPayload);
        }
        limits.validate_payload_size(size)?;
        if actual_digest != self.descriptor.artifact_digest {
            return Err(ModuleInstallationError::PayloadDigestMismatch {
                expected: self.descriptor.artifact_digest.clone(),
                actual: actual_digest,
            });
        }
        if !valid_media_type_for(self.descriptor.payload_kind, &self.media_type) {
            return Err(ModuleInstallationError::UnexpectedMediaType {
                expected: expected_media_types_for(self.descriptor.payload_kind).to_string(),
                actual: self.media_type.clone(),
            });
        }
        Ok(())
    }

    pub fn release_ref(&self) -> ArtifactReleaseRef {
        self.descriptor.release_ref()
    }
}

async fn sha256_file(path: &std::path::Path) -> Result<(u64, String), ModuleInstallationError> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|error| ModuleInstallationError::Registry(error.to_string()))?;
    let mut size = 0_u64;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .await
            .map_err(|error| ModuleInstallationError::Registry(error.to_string()))?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hasher.update(&buffer[..read]);
    }
    Ok((size, format!("sha256:{}", hex::encode(hasher.finalize()))))
}

/// The durable record owned by the module control plane after a package passed
/// identity verification. It is sufficient to construct an isolated execution
/// request without reopening the server's source or Cargo graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledModuleArtifact {
    pub installation_id: Uuid,
    /// Stable opaque identity of retained mutable artifact state. It survives
    /// a compatible update and is never derived from a module slug or version.
    pub data_owner_id: Uuid,
    /// Opaque initial data instance allocated only for a declared data boundary.
    /// Tenant owner references select the current instance after a cutover.
    pub namespace_instance_id: Option<Uuid>,
    /// Logical secret bindings have an independent instance and never follow a
    /// structured-data purge or restore implicitly.
    pub secret_instance_id: Option<Uuid>,
    /// Exact mutable settings instance selected for this installation. It is
    /// distinct from the installation so compatible release changes keep one
    /// governed settings lineage.
    pub settings_instance_id: Uuid,
    pub scope: ModuleInstallationScope,
    pub reference: OciArtifactReference,
    pub release: ArtifactReleaseRef,
    pub descriptor: ModuleArtifactDescriptor,
    /// Exact admitted payload representation. Runtime must use this durable
    /// admission fact rather than infer a representation from payload kind.
    pub payload_media_type: String,
    /// Exact resolved dependencies admitted with this installation. Runtime
    /// execution receives only this immutable graph, never a live registry
    /// lookup or a floating version constraint.
    pub dependency_lock: ModuleDependencyLockGraph,
    /// Exact capability grants selected by the control plane for this
    /// installation, independent of the artifact declaration and policy.
    pub capability_grant_revision: u64,
    pub installed_at: DateTime<Utc>,
}

/// Installation ownership boundary used by host persistence adapters to apply
/// platform-wide or tenant-scoped storage and row-level security.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ModuleInstallationScope {
    Platform,
    Tenant { tenant_id: Uuid },
}

impl ModuleInstallationScope {
    /// A mutable owner command must carry the same tenant boundary as the
    /// installation/admission scope it is allowed to affect.
    pub(crate) fn matches_command_context(&self, context: &ModuleCommandContext) -> bool {
        let scope_tenant_id = match self {
            Self::Platform => None,
            Self::Tenant { tenant_id } => Some(*tenant_id),
        };
        context.tenant_id == scope_tenant_id && context.validate().is_ok()
    }
}

/// Durable lifecycle state of an admitted installation. The initial admission
/// transaction persists `Admitted` at revision one; later lifecycle services
/// own the guarded transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactAdmissionStatus {
    Resolved,
    Verifying,
    Admitted,
    Installed,
    Active,
    Failed,
    Inactive,
    RolledBack,
}

impl ArtifactAdmissionStatus {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Resolved => "resolved",
            Self::Verifying => "verifying",
            Self::Admitted => "admitted",
            Self::Installed => "installed",
            Self::Active => "active",
            Self::Failed => "failed",
            Self::Inactive => "inactive",
            Self::RolledBack => "rolled_back",
        }
    }
}

impl InstalledModuleArtifact {
    pub fn validate_dependency_lock(&self) -> Result<(), ModuleInstallationError> {
        if self.installation_id.is_nil()
            || self.data_owner_id.is_nil()
            || self.settings_instance_id.is_nil()
        {
            return Err(ModuleInstallationError::DependencyLock(
                "artifact installation persistence identities must be non-nil".into(),
            ));
        }
        let declares_data = self.descriptor.persistence_contract.is_some();
        let declares_secrets = self
            .descriptor
            .capabilities
            .iter()
            .any(|capability| capability.as_str() == "platform.secrets");
        if self.namespace_instance_id.is_some() != declares_data
            || self.secret_instance_id.is_some() != declares_secrets
            || self.namespace_instance_id.is_some_and(|id| id.is_nil())
            || self.secret_instance_id.is_some_and(|id| id.is_nil())
        {
            return Err(ModuleInstallationError::DependencyLock(
                "artifact instance identities must match declared mutable boundaries".into(),
            ));
        }
        self.dependency_lock
            .validate()
            .map_err(|error| ModuleInstallationError::DependencyLock(error.to_string()))?;
        if self
            .dependency_lock
            .nodes
            .iter()
            .any(|node| node.slug == self.descriptor.slug)
        {
            return Err(ModuleInstallationError::DependencyLock(
                "resolved graph must not include the root artifact as a dependency".into(),
            ));
        }
        let mut reachable = BTreeSet::new();
        let mut pending = self
            .descriptor
            .dependencies
            .iter()
            .map(|dependency| dependency.slug.as_str())
            .collect::<Vec<_>>();
        while let Some(slug) = pending.pop() {
            if !reachable.insert(slug) {
                continue;
            }
            let node = self
                .dependency_lock
                .nodes
                .iter()
                .find(|node| node.slug == slug)
                .ok_or_else(|| {
                    ModuleInstallationError::DependencyLock(format!(
                        "resolved graph does not select declared dependency `{slug}`"
                    ))
                })?;
            pending.extend(node.dependencies.iter().map(String::as_str));
        }
        if reachable.len() != self.dependency_lock.nodes.len() {
            return Err(ModuleInstallationError::DependencyLock(
                "resolved graph contains dependencies unreachable from the artifact descriptor"
                    .into(),
            ));
        }
        for dependency in &self.descriptor.dependencies {
            let node = self
                .dependency_lock
                .nodes
                .iter()
                .find(|node| node.slug == dependency.slug)
                .ok_or_else(|| {
                    ModuleInstallationError::DependencyLock(format!(
                        "missing lock node for declared dependency `{}`",
                        dependency.slug
                    ))
                })?;
            let version = Version::parse(&node.version).map_err(|error| {
                ModuleInstallationError::DependencyLock(format!(
                    "resolved dependency `{}` has invalid version: {error}",
                    node.slug
                ))
            })?;
            let requirement = parse_module_version_requirement(&dependency.version_requirement)
                .map_err(|error| {
                    ModuleInstallationError::DependencyLock(format!(
                        "declared dependency `{}` has invalid requirement: {error}",
                        dependency.slug
                    ))
                })?;
            if !requirement.matches(&version) {
                return Err(ModuleInstallationError::DependencyLock(format!(
                    "resolved dependency `{}` version `{version}` does not satisfy `{}`",
                    dependency.slug, dependency.version_requirement
                )));
            }
        }
        Ok(())
    }

    pub fn sandbox_request(
        &self,
        payload: Vec<u8>,
        context: SandboxContext,
        input: Value,
        policy: SandboxPolicy,
    ) -> Result<SandboxRequest, ModuleInstallationError> {
        self.validate_dependency_lock()?;
        if !valid_media_type_for(self.descriptor.payload_kind, &self.payload_media_type) {
            return Err(ModuleInstallationError::UnexpectedMediaType {
                expected: expected_media_types_for(self.descriptor.payload_kind).to_string(),
                actual: self.payload_media_type.clone(),
            });
        }
        let executor = self
            .descriptor
            .payload_kind
            .sandbox_executor()
            .ok_or(ModuleInstallationError::StaticPromotionRequired)?;
        for grant in &policy.grants {
            if !self.descriptor.capabilities.contains(&grant.name) {
                return Err(ModuleInstallationError::UndeclaredCapability(
                    grant.name.as_str().to_string(),
                ));
            }
        }
        let payload_digest = sha256_digest(&payload);
        if payload_digest != self.descriptor.artifact_digest {
            return Err(ModuleInstallationError::PayloadDigestMismatch {
                expected: self.descriptor.artifact_digest.clone(),
                actual: payload_digest,
            });
        }

        let input = if self.descriptor.payload_kind == ArtifactPayloadKind::Rhai {
            serde_json::to_value(RhaiBindingInput::new(input))
                .map_err(|error| ModuleInstallationError::RhaiBinding(error.to_string()))?
        } else {
            input
        };

        Ok(SandboxRequest {
            subject: SandboxSubject::ModuleArtifact {
                installation_id: self.installation_id,
                slug: self.release.slug.clone(),
                version: self.release.version.clone(),
                digest: self.release.digest.clone(),
            },
            context,
            payload: SandboxPayload {
                executor,
                media_type: self.payload_media_type.clone(),
                digest: self.release.digest.clone(),
                runtime_abi: self.descriptor.runtime_abi.clone(),
                entrypoint: self.descriptor.entrypoint.clone(),
                bytes: payload,
            },
            input,
            rhai_scope: None,
            policy,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagedArtifactBlob {
    pub stage_id: Uuid,
    pub digest: String,
    pub media_type: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub staging_object_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactVerificationEvidence {
    pub manifest_digest: String,
    pub payload_digest: String,
    pub media_type: String,
    pub signer_identity: String,
    pub trust_policy_revision: u64,
    pub capability_policy_revision: u64,
    pub signature_verified: bool,
    pub provenance_verified: bool,
    pub sbom_verified: bool,
    pub license_policy_verified: bool,
    pub vulnerability_policy_verified: bool,
    pub evidence: Vec<TrustEvidenceReference>,
    pub verified_at: DateTime<Utc>,
}

impl ArtifactVerificationEvidence {
    pub(super) fn from_decision(
        artifact: &InstalledModuleArtifact,
        media_type: &str,
        decision: TrustVerificationDecision,
        verified_at: DateTime<Utc>,
    ) -> Self {
        Self::from_decision_parts(
            &artifact.reference,
            &artifact.descriptor,
            media_type,
            decision,
            verified_at,
        )
    }

    pub(super) fn from_decision_parts(
        reference: &OciArtifactReference,
        descriptor: &ModuleArtifactDescriptor,
        media_type: &str,
        decision: TrustVerificationDecision,
        verified_at: DateTime<Utc>,
    ) -> Self {
        Self {
            manifest_digest: reference.digest.clone(),
            payload_digest: descriptor.artifact_digest.clone(),
            media_type: media_type.to_string(),
            signer_identity: decision.signer_identity,
            trust_policy_revision: decision.trust_policy_revision,
            capability_policy_revision: decision.capability_policy_revision,
            signature_verified: decision.signature_verified,
            provenance_verified: decision.provenance_verified,
            sbom_verified: decision.sbom_verified,
            license_policy_verified: decision.license_policy_verified,
            vulnerability_policy_verified: decision.vulnerability_policy_verified,
            evidence: decision.evidence,
            verified_at,
        }
    }

    /// Reconstructs the canonical verifier decision carried by this persisted
    /// evidence. Admission policy is evaluated only by
    /// [`TrustVerificationDecision`]; persisted evidence does not maintain a
    /// second copy of that logic.
    pub(crate) fn decision(&self) -> TrustVerificationDecision {
        TrustVerificationDecision {
            signer_identity: self.signer_identity.clone(),
            trust_policy_revision: self.trust_policy_revision,
            capability_policy_revision: self.capability_policy_revision,
            signature_verified: self.signature_verified,
            provenance_verified: self.provenance_verified,
            sbom_verified: self.sbom_verified,
            license_policy_verified: self.license_policy_verified,
            vulnerability_policy_verified: self.vulnerability_policy_verified,
            evidence: self.evidence.clone(),
        }
    }
}

/// Durable state of the RBAC permission projection for one admitted
/// installation.
///
/// Admission and permission projection are separate side effects owned by
/// different boundaries. `Pending` therefore remains explicit in the
/// admission result until the shared RBAC port has admitted the release
/// definitions and projected them into the installation scope. `NotRequired`
/// is the empty/no-grants baseline, not a durable release admission witness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactPermissionRegistrationStatus {
    NotRequired,
    Pending,
    Registered,
}

impl ArtifactPermissionRegistrationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotRequired => "not_required",
            Self::Pending => "pending",
            Self::Registered => "registered",
        }
    }

    pub(super) fn from_store_str(value: &str) -> Result<Self, ModuleInstallationError> {
        match value {
            "not_required" => Ok(Self::NotRequired),
            "pending" => Ok(Self::Pending),
            "registered" => Ok(Self::Registered),
            _ => Err(ModuleInstallationError::Store(format!(
                "stored artifact permission registration status `{value}` is unsupported"
            ))),
        }
    }
}

pub(super) fn initial_permission_registration_status(
    descriptor: &ModuleArtifactDescriptor,
) -> ArtifactPermissionRegistrationStatus {
    if descriptor.permissions.is_empty() {
        ArtifactPermissionRegistrationStatus::NotRequired
    } else {
        ArtifactPermissionRegistrationStatus::Pending
    }
}

/// Stable acknowledgement of one owner admission command. Retries return the
/// original installation identity and never create another release selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactAdmissionResult {
    pub installation_id: Uuid,
    pub created: bool,
    pub permission_registration: ArtifactPermissionRegistrationStatus,
}

/// Stored evidence required to replay one admission without consulting the
/// distribution registry again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactAdmissionReplay {
    pub result: ArtifactAdmissionResult,
    pub descriptor: ModuleArtifactDescriptor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactAdmissionStage {
    Staged,
    CasPublished,
    DbCommitted,
    Failed,
}
