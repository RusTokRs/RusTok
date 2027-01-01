//! Versioned isolated-build request/result protocol and read-only completed owner projection.
//! No SQL, execution claim authority, worker implementation or registry client.
use crate::{
    ArtifactReleaseRef, MAX_BUILD_REFERENCE_BYTES, ModuleBuildProtocolError, ModuleBuildScenario,
    ModuleCommandContext, OciArtifactReference, is_sha256_digest as valid_digest,
    valid_parent_release_lineage, validate_build_scenario,
};
use async_trait::async_trait;
use rustok_api::is_valid_module_slug;
use rustok_sandbox::LocalSandboxScenarioComparison;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const MAX_BUILD_TEXT_BYTES: usize = 256;
const MAX_BUILD_VERSION_BYTES: usize = 128;
const MAX_ALLOWED_REGISTRIES: usize = 16;
const MAX_SCOPED_ENDPOINTS: usize = 16;
const MAX_VALIDATION_PROFILES: usize = 8;
const MAX_CPU_CORES: u16 = 64;
const MAX_MEMORY_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const MAX_DISK_BYTES: u64 = 100 * 1024 * 1024 * 1024;
const MAX_PROCESSES: u16 = 1_024;
const MAX_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_BUILD_DIAGNOSTICS: usize = 32;
pub const MAX_BUILD_WALL_CLOCK_MS: u64 = 2 * 60 * 60 * 1_000;
/// Current transport contract version for isolated module build workers.
pub const MODULE_BUILD_PROTOCOL_VERSION: u32 = 9;
/// Exact independently deployed WIT world admitted by the current build path.
pub const MODULE_BUILD_WIT_WORLD: &str = "rustok:module/module-runtime";
pub const MODULE_BUILD_WIT_VERSION: &str = "1.0.0";
/// Runtime ABI selected by the current Component Model host.
pub const MODULE_BUILD_RUNTIME_ABI: &str = "rustok:module/runtime@1";
/// Rust component target supported by the fixed worker toolchain.
pub const MODULE_BUILD_COMPONENT_TARGET: &str = "wasm32-wasip2";
/// Immutable request submitted by the control plane to an isolated worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildRequest {
    pub protocol_version: u32,
    pub request_id: Uuid,
    pub context: ModuleCommandContext,
    pub project_id: String,
    pub source: ModuleBuildSource,
    /// One immutable source-tree-local sandbox scenario that every successful
    /// build must execute through the isolated job.
    pub scenario: ModuleBuildScenario,
    pub expected_module_slug: String,
    pub expected_version: String,
    /// Optional immutable Rhai release rewritten by this Rust/WASM source.
    /// The governance owner revalidates the active published predecessor when
    /// it stages and publishes the completed build.
    pub parent_release: Option<ArtifactReleaseRef>,
    pub runtime_abi: String,
    pub wit: ModuleBuildWitContract,
    pub toolchain: ModuleBuildToolchain,
    pub authoring: ModuleBuildAuthoring,
    pub dependency_policy: ModuleBuildDependencyPolicy,
    pub limits: ModuleBuildLimits,
    pub network_policy: ModuleBuildNetworkPolicy,
    pub validation_profiles: Vec<ModuleBuildValidationProfile>,
    pub attempt: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildSource {
    pub reference: String,
    pub digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildWitContract {
    pub world: String,
    pub version: String,
}

impl ModuleBuildWitContract {
    /// Digest of the exact WIT contract the worker must inspect for protocol v1.
    pub fn protocol_digest(&self) -> String {
        protocol_digest("rustok.module.build.wit.v1", &[&self.world, &self.version])
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildToolchain {
    pub rust_toolchain: String,
    pub component_target: String,
}

impl ModuleBuildToolchain {
    /// Digest of the exact toolchain selection the worker must use for protocol v1.
    pub fn protocol_digest(&self) -> String {
        protocol_digest(
            "rustok.module.build.toolchain.v1",
            &[&self.rust_toolchain, &self.component_target],
        )
    }
}

/// Independently versioned authoring inputs bound to build provenance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildAuthoring {
    pub sdk_version: String,
    pub template_version: String,
}

impl ModuleBuildAuthoring {
    fn validate(&self) -> Result<(), ModuleBuildProtocolError> {
        for version in [&self.sdk_version, &self.template_version] {
            if version.len() > MAX_BUILD_VERSION_BYTES || Version::parse(version).is_err() {
                return Err(ModuleBuildProtocolError::InvalidRequest);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildDependencyPolicy {
    pub lock_digest: String,
    pub allowed_registries: Vec<String>,
    pub allow_git_dependencies: bool,
    pub allow_build_scripts: bool,
    pub allow_native_links: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildLimits {
    pub cpu_cores: u16,
    pub memory_bytes: u64,
    pub disk_bytes: u64,
    pub process_limit: u16,
    pub output_bytes: u64,
    pub wall_clock_ms: u64,
}

/// Network may be used only for a reviewed dependency-materialization phase.
/// Compilation, tests, inspection, and publication remain network-denied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuildNetworkPolicy {
    Denied,
    ScopedDependencyMaterialization { endpoints: Vec<String> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuildValidationProfile {
    Format,
    Check,
    Lint,
    Test,
    DependencyPolicy,
    Vulnerability,
}

/// Terminal outcome for one requested, image-owned validation profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuildValidationOutcome {
    Passed,
    Failed,
}

/// Machine-readable outcome for one requested validation profile. Raw command
/// output remains behind the separately authorized evidence references.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildValidationResult {
    pub profile: ModuleBuildValidationProfile,
    pub outcome: ModuleBuildValidationOutcome,
}

/// Terminal worker result. Payload, SBOM, provenance, and logs are immutable
/// references, never inline bytes or reusable credentials.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildResult {
    pub protocol_version: u32,
    pub request_id: Uuid,
    pub tenant_id: Uuid,
    pub attempt: u32,
    pub outcome: ModuleBuildOutcome,
    pub source_digest: String,
    pub dependency_lock_digest: String,
    pub toolchain_digest: String,
    pub wit_digest: String,
    pub component_digest: Option<String>,
    pub sbom_digest: Option<String>,
    pub provenance_digest: Option<String>,
    pub component_interface: Option<ModuleBuildComponentInterface>,
    pub evidence: ModuleBuildEvidence,
    /// Present only after the worker has published a verified successful build.
    /// Runner output must leave this unset; the owner persists a successful
    /// result only after it carries digest-pinned publication identity.
    pub publication: Option<ModuleBuildPublicationReceipt>,
    pub metrics: ModuleBuildMetrics,
    pub retryable: bool,
    pub next_action: ModuleBuildNextAction,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuildOutcome {
    Succeeded,
    Failed(ModuleBuildFailureCode),
    Cancelled,
    Nondeterministic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuildFailureCode {
    SourceDigestMismatch,
    UnsafeArchive,
    SourceManifestInvalid,
    ScenarioContractInvalid,
    DependencyPolicyDenied,
    BuildScriptDenied,
    NativeLinkDenied,
    ResourceLimitExceeded,
    NetworkPolicyDenied,
    ValidationFailed,
    WitContractMismatch,
    ComponentInspectionFailed,
    ArtifactDescriptorInvalid,
    SbomGenerationFailed,
    ProvenanceGenerationFailed,
    PublicationFailed,
    WorkerUnavailable,
    Internal,
}

impl ModuleBuildFailureCode {
    /// Canonical lifecycle stage for a terminal worker failure.
    pub const fn diagnostic_stage(self) -> ModuleBuildDiagnosticStage {
        match self {
            Self::SourceDigestMismatch
            | Self::UnsafeArchive
            | Self::SourceManifestInvalid
            | Self::ScenarioContractInvalid => ModuleBuildDiagnosticStage::Source,
            Self::DependencyPolicyDenied
            | Self::BuildScriptDenied
            | Self::NativeLinkDenied
            | Self::NetworkPolicyDenied => ModuleBuildDiagnosticStage::DependencyPolicy,
            Self::ValidationFailed => ModuleBuildDiagnosticStage::Validation,
            Self::WitContractMismatch
            | Self::ComponentInspectionFailed
            | Self::ArtifactDescriptorInvalid => ModuleBuildDiagnosticStage::ComponentInspection,
            Self::SbomGenerationFailed | Self::ProvenanceGenerationFailed => {
                ModuleBuildDiagnosticStage::Evidence
            }
            Self::PublicationFailed => ModuleBuildDiagnosticStage::Publication,
            Self::ResourceLimitExceeded | Self::WorkerUnavailable | Self::Internal => {
                ModuleBuildDiagnosticStage::Worker
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildComponentInterface {
    pub exports: Vec<String>,
    pub imports: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildEvidence {
    pub log_reference: String,
    pub policy_report_reference: String,
    /// Ordered outcomes for requested validation profiles. Successful builds
    /// report every requested profile as passed.
    pub validation_results: Vec<ModuleBuildValidationResult>,
    /// Redacted comparison evidence for the exact request-bound scenario.
    /// Inputs, fixtures, expected output, and execution metrics are absent.
    pub scenario_comparison: Option<LocalSandboxScenarioComparison>,
    /// Bounded stable diagnostics for CLI, Alloy, CI, and admin consumers.
    /// They intentionally do not contain a compiler line, file path, or runner
    /// output; consumers can retrieve the separately authorized log reference.
    #[serde(default)]
    pub diagnostics: Vec<ModuleBuildDiagnostic>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuildDiagnosticStage {
    Source,
    DependencyPolicy,
    Build,
    Validation,
    ComponentInspection,
    Evidence,
    Publication,
    Worker,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildDiagnostic {
    pub stage: ModuleBuildDiagnosticStage,
    pub code: ModuleBuildFailureCode,
}

/// Authority that created the signature recorded by an isolated build worker.
/// Author signatures and marketplace approvals are separate governance facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuildSignatureAuthority {
    BuildService,
}

/// Digest-pinned OCI identities emitted only after publication of the verified
/// payload and its Cosign signature manifest. The independent verification
/// receipt persists digests of signed SBOM/provenance evidence after it verifies
/// the publication through the registry's active Cosign layout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildPublicationReceipt {
    pub artifact: OciArtifactReference,
    pub signature_manifest: OciArtifactReference,
    pub signature_authority: ModuleBuildSignatureAuthority,
}

impl ModuleBuildPublicationReceipt {
    pub fn validate(&self) -> Result<(), ModuleBuildProtocolError> {
        for reference in [&self.artifact, &self.signature_manifest] {
            reference
                .validate()
                .map_err(|_| ModuleBuildProtocolError::InvalidResult)?;
        }
        if self.signature_manifest.registry != self.artifact.registry
            || self.signature_manifest.repository != self.artifact.repository
        {
            return Err(ModuleBuildProtocolError::InvalidResult);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildMetrics {
    pub duration_ms: u64,
    pub peak_memory_bytes: u64,
    pub output_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuildNextAction {
    AdmitArtifact,
    RetryBuild,
    ReviseSource,
    EscalatePolicy,
    None,
}

/// Deployment adapter for the isolated worker protocol. Its production
/// implementation must communicate with a separately deployed worker and must
/// not run Cargo in the server or runtime process.
#[async_trait]
pub trait ModuleBuildWorker: Send + Sync {
    async fn execute_build(
        &self,
        request: ModuleBuildRequest,
        fence: ModuleBuildExecutionFence,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError>;

    /// Read-only recovery of a previously persisted exact worker result.
    /// Missing local or remote evidence is never permission to execute.
    async fn recover_completed(
        &self,
        request: ModuleBuildRequest,
        fence: ModuleBuildExecutionFence,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError>;
}

/// Read-only owner port for one completed immutable module build. Another
/// module consumes this port instead of accepting a caller-supplied
/// request/result pair or reading the build-owner database directly.
#[async_trait]
pub trait ModuleBuildResultReader: Send + Sync {
    async fn load_completed(
        &self,
        tenant_id: Uuid,
        request_id: Uuid,
    ) -> Result<ModuleBuildCompletedResult, ModuleBuildProtocolError>;
}

/// Runtime health evidence for a separately deployed module build worker.
///
/// Transport readiness must use this worker-owned probe rather than assuming
/// that a bound mTLS listener implies an available hardened build runtime.
pub trait ModuleBuildWorkerReadiness: Send + Sync {
    fn is_ready(&self) -> bool;
}

/// Durable acknowledgement of a build submission. `created` is false only
/// when the exact tenant/project idempotency key already queued this request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildSubmission {
    pub request_id: Uuid,
    pub revision: u64,
    pub created: bool,
}

/// Durable acknowledgement of a terminal worker result. `created` is false
/// only when the same immutable result was already recorded for this request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildResultRecord {
    pub request_id: Uuid,
    pub revision: u64,
    pub created: bool,
}

/// One durable immutable build pair loaded under its tenant scope. Consumers
/// use this instead of accepting a request/result pair from a host transport.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildCompletedResult {
    pub request: ModuleBuildRequest,
    pub result: ModuleBuildResult,
    pub revision: u64,
}

/// Worker-facing identity witness, not a database execution capability.
/// Only the owner can turn its private claim into a terminal mutation. Workers
/// bind this exact witness into their local receipt; old unbound receipts
/// cannot be attributed to the current claim after legacy takeover.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleBuildExecutionFence {
    pub claim_id: Uuid,
    pub revision: u64,
    pub tenant_id: Uuid,
    pub request_id: Uuid,
    pub attempt: u32,
}

impl ModuleBuildExecutionFence {
    /// Domain-separated identity for external launcher/materializer receipts.
    pub fn protocol_digest(&self) -> String {
        protocol_digest(
            "rustok.module.build.execution-fence.v1",
            &[
                &self.tenant_id.to_string(),
                &self.request_id.to_string(),
                &self.attempt.to_string(),
                &self.claim_id.to_string(),
                &self.revision.to_string(),
            ],
        )
    }

    pub fn validate_against(
        &self,
        request: &ModuleBuildRequest,
    ) -> Result<(), ModuleBuildProtocolError> {
        if self.claim_id.is_nil()
            || self.revision <= 1
            || self.tenant_id.is_nil()
            || self.request_id.is_nil()
            || self.attempt == 0
            || Some(self.tenant_id) != request.context.tenant_id
            || self.request_id != request.request_id
            || self.attempt != request.attempt
        {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        Ok(())
    }
}

impl ModuleBuildRequest {
    pub fn validate(&self) -> Result<(), ModuleBuildProtocolError> {
        if self.protocol_version != MODULE_BUILD_PROTOCOL_VERSION
            || self.request_id.is_nil()
            || self.project_id.trim().is_empty()
            || self.attempt == 0
        {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        if !valid_parent_release_lineage(
            &self.parent_release,
            &self.expected_module_slug,
            &self.expected_version,
            &self.source.digest,
        ) {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        self.context
            .validate()
            .map_err(|_| ModuleBuildProtocolError::InvalidRequest)?;
        if !matches!(self.context.tenant_id, Some(tenant_id) if !tenant_id.is_nil()) {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        validate_build_text(&self.context.trace_id)?;
        validate_build_text(&self.project_id)?;
        if !is_valid_module_slug(&self.expected_module_slug) {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        validate_build_text(&self.expected_version)?;
        validate_build_text(&self.runtime_abi)?;
        validate_build_text(&self.wit.world)?;
        validate_build_text(&self.wit.version)?;
        validate_build_text(&self.toolchain.rust_toolchain)?;
        validate_build_text(&self.toolchain.component_target)?;
        if Version::parse(&self.expected_version).is_err()
            || Version::parse(&self.toolchain.rust_toolchain).is_err()
            || self.runtime_abi != MODULE_BUILD_RUNTIME_ABI
            || self.wit.world != MODULE_BUILD_WIT_WORLD
            || self.wit.version != MODULE_BUILD_WIT_VERSION
            || self.toolchain.component_target != MODULE_BUILD_COMPONENT_TARGET
        {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        self.authoring.validate()?;
        if !valid_digest(&self.source.digest) || !valid_digest(&self.dependency_policy.lock_digest)
        {
            return Err(ModuleBuildProtocolError::InvalidDigest);
        }
        validate_build_source(&self.source)?;
        validate_build_scenario(&self.scenario)?;
        validate_dependency_policy(&self.dependency_policy)?;
        self.limits.validate()?;
        validate_network_policy(&self.network_policy)?;
        if self.validation_profiles.is_empty()
            || self.validation_profiles.len() > MAX_VALIDATION_PROFILES
            || self
                .validation_profiles
                .iter()
                .enumerate()
                .any(|(index, profile)| self.validation_profiles[..index].contains(profile))
        {
            return Err(ModuleBuildProtocolError::InvalidValidationProfiles);
        }
        if !self
            .validation_profiles
            .contains(&ModuleBuildValidationProfile::Test)
        {
            return Err(ModuleBuildProtocolError::InvalidValidationProfiles);
        }
        Ok(())
    }
}

/// Checks immutable release-lineage shape shared by authoring and build
/// requests. Publication additionally proves that a supplied predecessor is
/// an active Rhai release under the governance transaction.
impl ModuleBuildLimits {
    pub fn validate(&self) -> Result<(), ModuleBuildProtocolError> {
        if self.cpu_cores == 0
            || self.cpu_cores > MAX_CPU_CORES
            || self.memory_bytes == 0
            || self.memory_bytes > MAX_MEMORY_BYTES
            || self.disk_bytes == 0
            || self.disk_bytes > MAX_DISK_BYTES
            || self.process_limit == 0
            || self.process_limit > MAX_PROCESSES
            || self.output_bytes == 0
            || self.output_bytes > MAX_OUTPUT_BYTES
            || self.wall_clock_ms == 0
            || self.wall_clock_ms > MAX_BUILD_WALL_CLOCK_MS
        {
            return Err(ModuleBuildProtocolError::InvalidLimits);
        }
        Ok(())
    }
}

impl ModuleBuildResult {
    pub fn validate_against(
        &self,
        request: &ModuleBuildRequest,
    ) -> Result<(), ModuleBuildProtocolError> {
        request.validate()?;
        let expected_toolchain_digest = request.toolchain.protocol_digest();
        let expected_wit_digest = request.wit.protocol_digest();
        if self.protocol_version != MODULE_BUILD_PROTOCOL_VERSION
            || self.protocol_version != request.protocol_version
            || self.request_id != request.request_id
            || Some(self.tenant_id) != request.context.tenant_id
            || self.attempt != request.attempt
            || self.source_digest != request.source.digest
            || self.dependency_lock_digest != request.dependency_policy.lock_digest
            || self.toolchain_digest != expected_toolchain_digest
            || self.wit_digest != expected_wit_digest
            || self.metrics.duration_ms > request.limits.wall_clock_ms
            || self.metrics.peak_memory_bytes > request.limits.memory_bytes
            || self.metrics.output_bytes > request.limits.output_bytes
        {
            return Err(ModuleBuildProtocolError::InvalidResult);
        }
        for digest in [
            &self.component_digest,
            &self.sbom_digest,
            &self.provenance_digest,
        ]
        .into_iter()
        .flatten()
        {
            if !valid_digest(digest) {
                return Err(ModuleBuildProtocolError::InvalidResult);
            }
        }
        if self
            .component_interface
            .as_ref()
            .is_some_and(|interface| !valid_component_interface(interface))
        {
            return Err(ModuleBuildProtocolError::InvalidResult);
        }
        if let Some(publication) = &self.publication {
            publication.validate()?;
        }
        if self.retryable != (self.next_action == ModuleBuildNextAction::RetryBuild) {
            return Err(ModuleBuildProtocolError::InvalidResult);
        }
        if !valid_validation_results(
            &self.evidence.validation_results,
            &request.validation_profiles,
            &self.outcome,
        ) {
            return Err(ModuleBuildProtocolError::InvalidResult);
        }
        let has_matching_scenario = self
            .evidence
            .scenario_comparison
            .as_ref()
            .is_some_and(|comparison| comparison.scenario_digest == request.scenario.digest);
        match &self.outcome {
            ModuleBuildOutcome::Succeeded => {
                if self.component_digest.is_none()
                    || self.sbom_digest.is_none()
                    || self.provenance_digest.is_none()
                    || self.component_interface.is_none()
                    || !has_matching_scenario
                    || self.retryable
                    || self.next_action != ModuleBuildNextAction::AdmitArtifact
                {
                    return Err(ModuleBuildProtocolError::InvalidResult);
                }
            }
            ModuleBuildOutcome::Failed(_) | ModuleBuildOutcome::Cancelled => {
                if self.next_action == ModuleBuildNextAction::AdmitArtifact
                    || self.publication.is_some()
                    || self.component_digest.is_some()
                    || self.sbom_digest.is_some()
                    || self.provenance_digest.is_some()
                    || self.component_interface.is_some()
                    || self.evidence.scenario_comparison.is_some()
                {
                    return Err(ModuleBuildProtocolError::InvalidResult);
                }
            }
            ModuleBuildOutcome::Nondeterministic => {
                if self.retryable
                    || self.next_action != ModuleBuildNextAction::EscalatePolicy
                    || self.publication.is_some()
                    || self.evidence.scenario_comparison.is_some()
                {
                    return Err(ModuleBuildProtocolError::InvalidResult);
                }
            }
        }
        validate_reference(&self.evidence.log_reference)?;
        validate_reference(&self.evidence.policy_report_reference)?;
        if self.evidence.diagnostics.len() > MAX_BUILD_DIAGNOSTICS
            || self
                .evidence
                .diagnostics
                .iter()
                .enumerate()
                .any(|(index, diagnostic)| {
                    self.evidence.diagnostics[..index]
                        .iter()
                        .any(|previous| previous == diagnostic)
                })
            || self
                .evidence
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.stage != diagnostic.code.diagnostic_stage())
        {
            return Err(ModuleBuildProtocolError::InvalidResult);
        }
        match &self.outcome {
            ModuleBuildOutcome::Failed(failure)
                if !self
                    .evidence
                    .diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == *failure) =>
            {
                return Err(ModuleBuildProtocolError::InvalidResult);
            }
            ModuleBuildOutcome::Succeeded if !self.evidence.diagnostics.is_empty() => {
                return Err(ModuleBuildProtocolError::InvalidResult);
            }
            _ => {}
        }
        Ok(())
    }
}

fn validate_dependency_policy(
    policy: &ModuleBuildDependencyPolicy,
) -> Result<(), ModuleBuildProtocolError> {
    if policy.allowed_registries.len() > MAX_ALLOWED_REGISTRIES
        || policy
            .allowed_registries
            .iter()
            .enumerate()
            .any(|(index, registry)| {
                registry.trim().is_empty()
                    || registry.len() > MAX_BUILD_REFERENCE_BYTES
                    || policy.allowed_registries[..index].contains(registry)
            })
    {
        return Err(ModuleBuildProtocolError::InvalidDependencyPolicy);
    }
    Ok(())
}

fn validate_network_policy(
    policy: &ModuleBuildNetworkPolicy,
) -> Result<(), ModuleBuildProtocolError> {
    match policy {
        ModuleBuildNetworkPolicy::Denied => Ok(()),
        ModuleBuildNetworkPolicy::ScopedDependencyMaterialization { endpoints }
            if !endpoints.is_empty()
                && endpoints.len() <= MAX_SCOPED_ENDPOINTS
                && endpoints.iter().enumerate().all(|(index, endpoint)| {
                    endpoint.starts_with("https://")
                        && endpoint.len() <= MAX_BUILD_REFERENCE_BYTES
                        && !endpoints[..index].contains(endpoint)
                }) =>
        {
            Ok(())
        }
        ModuleBuildNetworkPolicy::ScopedDependencyMaterialization { .. } => {
            Err(ModuleBuildProtocolError::InvalidNetworkPolicy)
        }
    }
}

fn validate_reference(value: &str) -> Result<(), ModuleBuildProtocolError> {
    if value.trim().is_empty()
        || value.len() > MAX_BUILD_REFERENCE_BYTES
        || value.contains(char::is_whitespace)
    {
        return Err(ModuleBuildProtocolError::InvalidReference);
    }
    Ok(())
}

fn validate_build_source(source: &ModuleBuildSource) -> Result<(), ModuleBuildProtocolError> {
    if !valid_digest(&source.digest) || source.reference != format!("cas://{}", source.digest) {
        return Err(ModuleBuildProtocolError::InvalidReference);
    }
    Ok(())
}

fn valid_component_interface(interface: &ModuleBuildComponentInterface) -> bool {
    for names in [&interface.exports, &interface.imports] {
        if names.len() > 128
            || names.iter().enumerate().any(|(index, name)| {
                name.trim().is_empty()
                    || name.len() > MAX_BUILD_TEXT_BYTES
                    || name.contains(char::is_control)
                    || names[..index].contains(name)
            })
        {
            return false;
        }
    }
    true
}

fn valid_validation_results(
    results: &[ModuleBuildValidationResult],
    requested: &[ModuleBuildValidationProfile],
    outcome: &ModuleBuildOutcome,
) -> bool {
    if results.len() > requested.len()
        || results
            .iter()
            .enumerate()
            .any(|(index, result)| requested.get(index) != Some(&result.profile))
    {
        return false;
    }
    match outcome {
        ModuleBuildOutcome::Succeeded => {
            results.len() == requested.len()
                && results
                    .iter()
                    .all(|result| result.outcome == ModuleBuildValidationOutcome::Passed)
        }
        ModuleBuildOutcome::Failed(ModuleBuildFailureCode::ValidationFailed) => {
            !results.is_empty()
                && results
                    .last()
                    .is_some_and(|result| result.outcome == ModuleBuildValidationOutcome::Failed)
                && results[..results.len() - 1]
                    .iter()
                    .all(|result| result.outcome == ModuleBuildValidationOutcome::Passed)
        }
        ModuleBuildOutcome::Failed(_)
        | ModuleBuildOutcome::Cancelled
        | ModuleBuildOutcome::Nondeterministic => results.is_empty(),
    }
}

pub fn validate_build_text(value: &str) -> Result<(), ModuleBuildProtocolError> {
    if value.trim().is_empty()
        || value.len() > MAX_BUILD_TEXT_BYTES
        || value.contains(char::is_control)
    {
        return Err(ModuleBuildProtocolError::InvalidRequest);
    }
    Ok(())
}

/// Produces a domain-separated SHA-256 digest over bounded protocol strings.
/// Request validation rejects control characters, so NUL safely delimits the
/// v1 fields without relying on a serializer implementation for evidence
/// identity.
fn protocol_digest(domain: &str, fields: &[&str]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    for field in fields {
        hasher.update([0]);
        hasher.update(field.as_bytes());
    }
    format!("sha256:{}", hex::encode(hasher.finalize()))
}
