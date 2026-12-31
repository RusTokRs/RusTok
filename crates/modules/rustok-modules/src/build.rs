//! Transport-neutral protocol for isolated untrusted module builds.
//!
//! The control plane owns immutable request/result evidence. A separately
//! deployed worker owns source materialization and command execution; neither
//! `apps/server` nor the runtime sandbox may implement this port in production.

use async_trait::async_trait;
use rustok_api::is_valid_module_slug;
use rustok_sandbox::LocalSandboxScenarioComparison;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::backend::{SupportedBackend, begin_snapshot_transaction};
use crate::trust::valid_digest;
use crate::{ArtifactReleaseRef, OciArtifactReference};

use crate::{
    ControlPlaneInfrastructure, ModuleCommandContext,
    data::{configure_tenant_scope, uuid_from_row},
};

const MAX_BUILD_REFERENCE_BYTES: usize = 512;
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
/// Maximum bounded owner inventory observation or page.
pub const MAX_BUILD_INVENTORY_ROWS: u32 = 4_096;
/// Largest explicit total budget for an offline, transaction-fenced settlement.
pub const MAX_BUILD_SETTLEMENT_ROWS: u32 = 1_000_000;
/// Bound the number of full request/result payloads loaded at a time.
const BUILD_SETTLEMENT_PAGE_ROWS: u32 = 256;
const MAX_WALL_CLOCK_MS: u64 = 2 * 60 * 60 * 1_000;
/// The deadline is a diagnostic threshold for unresolved execution, not
/// permission to replace the attempt. Exact late terminal evidence may settle
/// the original still-current claim; expiration never authorizes another run.
const BUILD_CLAIM_LEASE_SECONDS: u64 = MAX_WALL_CLOCK_MS / 1_000 + 5 * 60;

/// Canonical physical consumer group for the separately hosted build dispatcher.
pub const MODULE_BUILD_CONSUMER_GROUP: &str = "rustok-module-build-dispatcher";

/// Current transport contract version for isolated module build workers.
pub const MODULE_BUILD_PROTOCOL_VERSION: u32 = 9;
/// Exact independently deployed WIT world admitted by the current build path.
pub const MODULE_BUILD_WIT_WORLD: &str = "rustok:module/module-runtime";
pub const MODULE_BUILD_WIT_VERSION: &str = "1.0.0";
/// Runtime ABI selected by the current Component Model host.
pub const MODULE_BUILD_RUNTIME_ABI: &str = "rustok:module/runtime@1";
/// Rust component target supported by the fixed worker toolchain.
pub const MODULE_BUILD_COMPONENT_TARGET: &str = "wasm32-wasip2";
/// Canonical source-tree-relative scenario used by reviewed Rust Component
/// evolution candidates. The bytes remain in the source archive; the owner
/// carries this path and the scenario's canonical digest to the worker.
pub const MODULE_BUILD_SANDBOX_SCENARIO_PATH: &str = "tests/sandbox-scenario.json";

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

/// Immutable local scenario identity. The scenario bytes remain in the source
/// archive; only its safe relative path and canonical digest cross the worker
/// boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildScenario {
    pub source_path: String,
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
    fn validate(&self) -> Result<(), ModuleBuildProtocolError> {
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

/// Opaque owner-issued authority to execute one queued build request. It is
/// never sent to the worker as database authority. A separate identity witness
/// binds remote receipts. The owner uses the original fence to settle an
/// exact terminal result, including read-only recovery after expiry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleBuildExecutionClaim {
    tenant_id: Uuid,
    request_id: Uuid,
    revision: u64,
    claim_id: Uuid,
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

/// A queued build request paired with the sole live execution claim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleBuildClaimedRequest {
    pub request: ModuleBuildRequest,
    pub claim: ModuleBuildExecutionClaim,
}

/// Classification of one durable request at an inventory observation.
/// Neither a live claim nor an expired claim represents terminal settlement.
/// ExpiredClaim is the durable unresolved/reconciliation-required equivalent;
/// the original running row and claim identity remain unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuildObligationState {
    Queued,
    LiveClaim,
    ExpiredClaim,
    Completed,
    InvalidEvidence,
}

/// Owner inventory entry. Execution claim tokens and request/result payloads
/// are deliberately not exposed to the operator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModuleBuildObligation {
    pub tenant_id: Uuid,
    pub request_id: Uuid,
    pub revision: u64,
    pub state: ModuleBuildObligationState,
    /// Diagnostic digest only; never grants execution or settlement authority.
    pub execution_fence_digest: Option<String>,
    pub attempt: Option<u32>,
    pub observed_at: chrono::DateTime<chrono::Utc>,
    pub claimed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub lease_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// One bounded diagnostic observation, never a complete settlement witness.
/// Each next page samples a new owner snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModuleBuildObligationPage {
    pub entries: Vec<ModuleBuildObligation>,
    pub next_after_request_id: Option<Uuid>,
}

/// Failure of the transaction-bound Module Build settlement check.
#[derive(Debug, Error)]
pub enum ModuleBuildSettlementError {
    #[error(transparent)]
    Owner(#[from] ModuleBuildProtocolError),
    #[error("module build settlement requires current and complete owner visibility")]
    IncompleteVisibility,
    #[error("module build settlement row budget must be in 1..={MAX_BUILD_SETTLEMENT_ROWS}")]
    InvalidBudget,
    #[error("module build settlement exceeds its total row budget of {max_rows}")]
    BudgetExceeded { max_rows: u32 },
    #[error("module build request {request_id} in tenant {tenant_id} remains {state:?}")]
    Unsettled {
        tenant_id: Uuid,
        request_id: Uuid,
        state: ModuleBuildObligationState,
    },
}

/// Owner-side durable queue for isolated module builds. It performs no source
/// materialization and never invokes the worker directly; an outbox consumer
/// owns remote delivery to the worker deployment.
#[derive(Clone)]
pub struct SeaOrmModuleBuildService {
    db: DatabaseConnection,
    infrastructure: ControlPlaneInfrastructure,
}

impl SeaOrmModuleBuildService {
    pub fn new(db: DatabaseConnection) -> Self {
        let infrastructure = ControlPlaneInfrastructure::for_database(db.clone());
        Self::with_infrastructure(db, infrastructure)
    }

    pub fn with_infrastructure(
        db: DatabaseConnection,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self { db, infrastructure }
    }

    /// Inspect all tenants in one consistent, bounded observation. The caller
    /// must be a trusted maintenance composition using a database role that
    /// can see the whole relation. PostgreSQL rejects this query rather than
    /// silently applying RLS when that role lacks complete visibility.
    ///
    /// The returned entries are diagnostic evidence, not a write fence,
    /// a broker acknowledgement or permission to rebind a journal checkpoint.
    /// Exceeding the requested budget fails closed; no partial inventory is
    /// returned. The snapshot does not reserve subsequent queue transitions.
    pub async fn inspect_global_obligations(
        &self,
        max_rows: u32,
    ) -> Result<Vec<ModuleBuildObligation>, ModuleBuildProtocolError> {
        validate_build_inventory_budget(max_rows)?;
        let (transaction, backend) = self.inventory_snapshot().await?;
        let entries = read_global_build_obligations(&transaction, backend, max_rows).await?;
        transaction.commit().await.map_err(persistence_error)?;
        Ok(entries)
    }

    /// Trusted diagnostic only. The keyset page has complete visibility for
    /// its own snapshot, not a cross-page snapshot or broker settlement proof.
    pub async fn inspect_build_obligation_page(
        &self,
        after_request_id: Option<Uuid>,
        max_rows: u32,
    ) -> Result<ModuleBuildObligationPage, ModuleBuildProtocolError> {
        validate_build_inventory_budget(max_rows)?;
        if after_request_id.is_some_and(|id| id.is_nil()) {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        let (transaction, backend) = self.inventory_snapshot().await?;
        let page = read_build_obligation_page(
            &transaction,
            backend,
            InventorySelection::Page { after_request_id },
            max_rows,
        )
        .await?;
        transaction.commit().await.map_err(persistence_error)?;
        Ok(page)
    }

    /// Exact diagnostic under the same trusted visibility requirement, with
    /// explicit tenant identity. A miss cannot establish remote job absence.
    pub async fn inspect_build_obligation(
        &self,
        tenant_id: Uuid,
        request_id: Uuid,
    ) -> Result<ModuleBuildObligation, ModuleBuildProtocolError> {
        if tenant_id.is_nil() || request_id.is_nil() {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        let (transaction, backend) = self.inventory_snapshot().await?;
        let page = read_build_obligation_page(
            &transaction,
            backend,
            InventorySelection::Exact {
                tenant_id,
                request_id,
            },
            1,
        )
        .await?;
        if page.next_after_request_id.is_some() {
            return Err(ModuleBuildProtocolError::ExecutionClaimConflict);
        }
        let entry = page
            .entries
            .into_iter()
            .next()
            .ok_or(ModuleBuildProtocolError::UnknownRequest)?;
        transaction.commit().await.map_err(persistence_error)?;
        Ok(entry)
    }

    async fn inventory_snapshot(
        &self,
    ) -> Result<(DatabaseTransaction, SupportedBackend), ModuleBuildProtocolError> {
        let transaction = begin_snapshot_transaction(&self.db)
            .await
            .map_err(persistence_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(persistence_error)?;
        if backend == SupportedBackend::Postgres {
            transaction
                .execute_unprepared("SET LOCAL row_security = off")
                .await
                .map_err(persistence_error)?;
        }
        Ok((transaction, backend))
    }

    /// Prove all owner records are terminal while retaining the write fence
    /// on the caller's transaction. This is a trusted maintenance operation,
    /// not a tenant-facing API. Acquire it before any queue row lock or write;
    /// the enclosing coordinator must order other owner fences consistently,
    /// perform no subsequent queue mutation, and roll back on every error.
    ///
    /// PostgreSQL excludes both row-locking readers and writers (including
    /// direct SQL and new inserts), without waiting on an in-flight owner.
    /// SQLite reserves the database writer without updating an actual row.
    /// Scan bounded pages of full evidence under that one retained write
    /// fence, rejecting overflow of the caller's explicit total row budget.
    /// The proof lasts only until transaction end; it cannot authorize a
    /// separate transaction, external broker operation, or WAL rebind.
    pub async fn verify_global_settlement_in_tx(
        transaction: &DatabaseTransaction,
        max_rows: u32,
    ) -> Result<(), ModuleBuildSettlementError> {
        if !(1..=MAX_BUILD_SETTLEMENT_ROWS).contains(&max_rows) {
            return Err(ModuleBuildSettlementError::InvalidBudget);
        }
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(persistence_error)?;
        match backend {
            SupportedBackend::Postgres => {
                transaction
                    .execute_unprepared("LOCK TABLE module_build_requests IN EXCLUSIVE MODE NOWAIT")
                    .await
                    .map_err(persistence_error)?;
                // READ COMMITTED sees any writer that committed before the
                // relation lock; a historical MVCC snapshot cannot prove this.
                let visibility = transaction
                    .query_one_raw(Statement::from_string(
                        backend.db_backend(),
                        "SELECT current_setting('transaction_isolation') = 'read committed' AND NOT row_security_active('module_build_requests'::regclass) AS complete",
                    ))
                    .await
                    .map_err(persistence_error)?
                    .ok_or(ModuleBuildSettlementError::IncompleteVisibility)?;
                if !visibility
                    .try_get::<bool>("", "complete")
                    .map_err(persistence_error)?
                {
                    return Err(ModuleBuildSettlementError::IncompleteVisibility);
                }
            }
            SupportedBackend::Sqlite => {
                transaction
                    .execute_unprepared(
                        "UPDATE module_build_requests SET revision = revision WHERE 0",
                    )
                    .await
                    .map_err(persistence_error)?;
            }
        }
        // All pages share this same transaction and retained write fence.
        // In particular, a diagnostic continuation from another snapshot must
        // never authorize whole-ledger settlement.
        let mut remaining = max_rows;
        let mut after_request_id = None;
        loop {
            let page = read_build_obligation_page(
                transaction,
                backend,
                InventorySelection::Page { after_request_id },
                remaining.min(BUILD_SETTLEMENT_PAGE_ROWS),
            )
            .await?;
            remaining -= page.entries.len() as u32;
            for entry in page.entries {
                if entry.state != ModuleBuildObligationState::Completed {
                    return Err(ModuleBuildSettlementError::Unsettled {
                        tenant_id: entry.tenant_id,
                        request_id: entry.request_id,
                        state: entry.state,
                    });
                }
            }
            let Some(next) = page.next_after_request_id else {
                return Ok(());
            };
            if remaining == 0 {
                return Err(ModuleBuildSettlementError::BudgetExceeded { max_rows });
            }
            after_request_id = Some(next);
        }
    }

    pub async fn submit(
        &self,
        request: ModuleBuildRequest,
    ) -> Result<ModuleBuildSubmission, ModuleBuildProtocolError> {
        request.validate()?;
        let tenant_id = request
            .context
            .tenant_id
            .ok_or(ModuleBuildProtocolError::InvalidRequest)?;
        if tenant_id.is_nil() {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        let request_hash = build_request_hash(&request)?;
        let request_json = serde_json::to_value(&request)
            .map_err(|error| ModuleBuildProtocolError::Persistence(error.to_string()))?;
        let idempotency_key = request.context.idempotency_key.to_string();
        let transaction = self.db.begin().await.map_err(persistence_error)?;
        configure_tenant_scope(&transaction, tenant_id)
            .await
            .map_err(|error| ModuleBuildProtocolError::Persistence(error.to_string()))?;

        if let Some(existing) = existing_submission(
            &transaction,
            tenant_id,
            &request.project_id,
            &idempotency_key,
        )
        .await?
        {
            if existing.request_hash != request_hash {
                return Err(ModuleBuildProtocolError::IdempotencyConflict);
            }
            transaction.commit().await.map_err(persistence_error)?;
            return Ok(ModuleBuildSubmission {
                request_id: existing.request_id,
                revision: existing.revision,
                created: false,
            });
        }

        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(persistence_error)?;
        let inserted = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_build_requests \
                     (request_id, tenant_id, project_id, idempotency_key, request_hash, request, attempt, revision, status, created_at) \
                     VALUES ({}, {}, {}, {}, {}, {}, {}, 1, 'queued', {}) ON CONFLICT DO NOTHING",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                    backend.placeholder(7),
                    backend.now_sql(),
                ),
                vec![
                    backend.uuid_value(request.request_id),
                    backend.uuid_value(tenant_id),
                    request.project_id.clone().into(),
                    idempotency_key.clone().into(),
                    request_hash.clone().into(),
                    sea_orm::Value::Json(Some(Box::new(request_json))),
                    i64::from(request.attempt).into(),
                ],
            ))
            .await
            .map_err(persistence_error)?;
        if inserted.rows_affected() != 1 {
            let Some(existing) = existing_submission(
                &transaction,
                tenant_id,
                &request.project_id,
                &idempotency_key,
            )
            .await?
            else {
                return Err(ModuleBuildProtocolError::Persistence(
                    "module build request identifier collision".to_string(),
                ));
            };
            if existing.request_hash != request_hash {
                return Err(ModuleBuildProtocolError::IdempotencyConflict);
            }
            transaction.commit().await.map_err(persistence_error)?;
            return Ok(ModuleBuildSubmission {
                request_id: existing.request_id,
                revision: existing.revision,
                created: false,
            });
        }

        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    DomainEvent::ModuleBuildQueued {
                        request_id: request.request_id,
                        tenant_id,
                        project_id: request.project_id.clone(),
                        attempt: request.attempt,
                    },
                ),
            )
            .await
            .map_err(persistence_error)?;
        transaction.commit().await.map_err(persistence_error)?;
        Ok(ModuleBuildSubmission {
            request_id: request.request_id,
            revision: 1,
            created: true,
        })
    }

    /// Persists one terminal result after validating it against both the
    /// immutable request and exact current owner fence. A late terminal
    /// result can settle the original claim; expiry never grants execution to
    /// another dispatcher. Exact completed-result replay does not write again.
    pub async fn record_result(
        &self,
        claim: &ModuleBuildExecutionClaim,
        result: ModuleBuildResult,
    ) -> Result<ModuleBuildResultRecord, ModuleBuildProtocolError> {
        claim.validate()?;
        if result.tenant_id.is_nil()
            || result.tenant_id != claim.tenant_id
            || result.request_id != claim.request_id
        {
            return Err(ModuleBuildProtocolError::InvalidResult);
        }
        let result_hash = build_result_hash(&result)?;
        let result_json = serde_json::to_value(&result)
            .map_err(|error| ModuleBuildProtocolError::Persistence(error.to_string()))?;
        let transaction = self.db.begin().await.map_err(persistence_error)?;
        configure_tenant_scope(&transaction, result.tenant_id)
            .await
            .map_err(|error| ModuleBuildProtocolError::Persistence(error.to_string()))?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(persistence_error)?;
        let row =
            build_delivery_row(&transaction, backend, result.tenant_id, result.request_id).await?;
        let request = read_build_request(&row, result.tenant_id, result.request_id)?;
        result.validate_against(&request)?;
        if matches!(&result.outcome, ModuleBuildOutcome::Succeeded) && result.publication.is_none()
        {
            return Err(ModuleBuildProtocolError::InvalidResult);
        }
        let state = classify_build_obligation(&row, backend, &request)?;
        let revision = build_revision_from_row(&row)?;
        if state == ModuleBuildObligationState::Completed {
            verify_settled_claim(&row, backend, claim, revision)?;
            let stored_result = read_build_result(&row, &request)?;
            if build_result_hash(&stored_result)? != result_hash {
                return Err(ModuleBuildProtocolError::ResultConflict);
            }
            transaction.commit().await.map_err(persistence_error)?;
            return Ok(ModuleBuildResultRecord {
                request_id: result.request_id,
                revision,
                created: false,
            });
        }
        if !matches!(
            state,
            ModuleBuildObligationState::LiveClaim | ModuleBuildObligationState::ExpiredClaim
        ) || revision != claim.revision
        {
            return Err(ModuleBuildProtocolError::ExecutionClaimConflict);
        }
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_build_requests \
                     SET result = {}, result_hash = {}, status = 'completed', revision = revision + 1, \
                         settled_claim_id = execution_claim_id, execution_claim_id = NULL, \
                         lease_expires_at = NULL, completed_at = {} \
                     WHERE request_id = {} AND status = 'running' AND revision = {} \
                       AND execution_claim_id = {} AND tenant_id = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.lease_now_sql(),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                ),
                vec![
                    sea_orm::Value::Json(Some(Box::new(result_json))),
                    result_hash.into(),
                    backend.uuid_value(result.request_id),
                    i64::try_from(claim.revision)
                        .map_err(|_| ModuleBuildProtocolError::ExecutionClaimConflict)?
                        .into(),
                    backend.uuid_value(claim.claim_id),
                    backend.uuid_value(claim.tenant_id),
                ],
            ))
            .await
            .map_err(persistence_error)?;
        if updated.rows_affected() != 1 {
            return Err(ModuleBuildProtocolError::ExecutionClaimConflict);
        }
        let revision = next_build_revision(revision)?;
        // A row count is not proof of the exact persisted terminal effect.
        let persisted =
            build_delivery_row(&transaction, backend, result.tenant_id, result.request_id).await?;
        let persisted_request =
            read_build_request(&persisted, result.tenant_id, result.request_id)?;
        if persisted_request != request
            || classify_build_obligation(&persisted, backend, &persisted_request)?
                != ModuleBuildObligationState::Completed
            || build_revision_from_row(&persisted)? != revision
            || read_build_result(&persisted, &persisted_request)? != result
        {
            return Err(ModuleBuildProtocolError::ResultConflict);
        }
        verify_settled_claim(&persisted, backend, claim, revision)?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &request.context,
                    DomainEvent::ModuleBuildCompleted {
                        request_id: result.request_id,
                        tenant_id: result.tenant_id,
                        outcome: build_outcome_name(&result.outcome).to_string(),
                        retryable: result.retryable,
                    },
                ),
            )
            .await
            .map_err(persistence_error)?;
        transaction.commit().await.map_err(persistence_error)?;
        Ok(ModuleBuildResultRecord {
            request_id: result.request_id,
            revision,
            created: true,
        })
    }

    /// Claims the exact immutable queued event under tenant RLS. A running
    /// claim (live or expired) can never authorize another execution.
    pub async fn claim_queued(
        &self,
        tenant_id: Uuid,
        request_id: Uuid,
        project_id: &str,
        attempt: u32,
    ) -> Result<ModuleBuildClaimedRequest, ModuleBuildProtocolError> {
        validate_delivery_identity(tenant_id, request_id, project_id, attempt)?;
        let transaction = self.db.begin().await.map_err(persistence_error)?;
        configure_tenant_scope(&transaction, tenant_id)
            .await
            .map_err(persistence_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(persistence_error)?;
        let row = build_delivery_row(&transaction, backend, tenant_id, request_id).await?;
        let request = read_build_request(&row, tenant_id, request_id)?;
        validate_delivery_request(&request, project_id, attempt)?;
        let state = classify_build_obligation(&row, backend, &request)?;
        match state {
            ModuleBuildObligationState::Queued => {}
            ModuleBuildObligationState::Completed => {
                return Err(ModuleBuildProtocolError::NotQueued);
            }
            ModuleBuildObligationState::LiveClaim => {
                return Err(ModuleBuildProtocolError::ExecutionInProgress);
            }
            ModuleBuildObligationState::ExpiredClaim => {
                return Err(ModuleBuildProtocolError::ReconciliationRequired);
            }
            ModuleBuildObligationState::InvalidEvidence => {
                return Err(ModuleBuildProtocolError::ExecutionClaimConflict);
            }
        }
        let revision = build_revision_from_row(&row)?;
        let claim_id = self.infrastructure.new_id();
        if claim_id.is_nil() {
            return Err(ModuleBuildProtocolError::ExecutionClaimConflict);
        }
        let updated = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_build_requests \
                     SET status = 'running', revision = revision + 1, execution_claim_id = {}, \
                         lease_expires_at = {}, claimed_at = {} \
                     WHERE request_id = {} AND revision = {} AND tenant_id = {} AND status = 'queued'",
                    backend.placeholder(1),
                    build_claim_expiry_expression(backend),
                    backend.lease_now_sql(),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                ),
                vec![
                    backend.uuid_value(claim_id),
                    backend.uuid_value(request_id),
                    i64::try_from(revision)
                        .map_err(|_| ModuleBuildProtocolError::ExecutionClaimConflict)?
                        .into(),
                    backend.uuid_value(tenant_id),
                ],
            ))
            .await
            .map_err(persistence_error)?;
        if updated.rows_affected() != 1 {
            return Err(ModuleBuildProtocolError::ExecutionInProgress);
        }
        let claim = ModuleBuildExecutionClaim {
            tenant_id,
            request_id,
            revision: next_build_revision(revision)?,
            claim_id,
        };
        let persisted = build_delivery_row(&transaction, backend, tenant_id, request_id).await?;
        let persisted_request = read_build_request(&persisted, tenant_id, request_id)?;
        if persisted_request != request
            || classify_build_obligation(&persisted, backend, &persisted_request)?
                != ModuleBuildObligationState::LiveClaim
            || build_revision_from_row(&persisted)? != claim.revision
            || backend
                .optional_uuid_from_row(&persisted, "execution_claim_id")
                .map_err(persistence_error)?
                != Some(claim.claim_id)
        {
            return Err(ModuleBuildProtocolError::ExecutionClaimConflict);
        }
        transaction.commit().await.map_err(persistence_error)?;
        Ok(ModuleBuildClaimedRequest { request, claim })
    }

    /// Read the original running fence for result recovery only. The caller
    /// must not use this to call the execution RPC.
    async fn recovery_claim(
        &self,
        tenant_id: Uuid,
        request_id: Uuid,
        project_id: &str,
        attempt: u32,
    ) -> Result<(ModuleBuildClaimedRequest, ModuleBuildObligationState), ModuleBuildProtocolError>
    {
        validate_delivery_identity(tenant_id, request_id, project_id, attempt)?;
        let transaction = self.db.begin().await.map_err(persistence_error)?;
        configure_tenant_scope(&transaction, tenant_id)
            .await
            .map_err(persistence_error)?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(persistence_error)?;
        let row = build_delivery_row(&transaction, backend, tenant_id, request_id).await?;
        let request = read_build_request(&row, tenant_id, request_id)?;
        validate_delivery_request(&request, project_id, attempt)?;
        let state = classify_build_obligation(&row, backend, &request)?;
        match state {
            ModuleBuildObligationState::Completed => {
                return Err(ModuleBuildProtocolError::NotQueued);
            }
            ModuleBuildObligationState::LiveClaim | ModuleBuildObligationState::ExpiredClaim => {}
            _ => return Err(ModuleBuildProtocolError::ExecutionClaimConflict),
        }
        let claim = ModuleBuildExecutionClaim {
            tenant_id,
            request_id,
            revision: build_revision_from_row(&row)?,
            claim_id: backend
                .optional_uuid_from_row(&row, "execution_claim_id")
                .map_err(persistence_error)?
                .ok_or(ModuleBuildProtocolError::ExecutionClaimConflict)?,
        };
        claim.validate()?;
        transaction.commit().await.map_err(persistence_error)?;
        Ok((ModuleBuildClaimedRequest { request, claim }, state))
    }

    /// Loads one completed immutable build request/result pair under tenant RLS.
    /// The result is revalidated against its stored request before it crosses
    /// into another owner boundary such as release staging.
    pub async fn load_completed(
        &self,
        tenant_id: Uuid,
        request_id: Uuid,
    ) -> Result<ModuleBuildCompletedResult, ModuleBuildProtocolError> {
        if tenant_id.is_nil() || request_id.is_nil() {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        let transaction = self.db.begin().await.map_err(persistence_error)?;
        configure_tenant_scope(&transaction, tenant_id)
            .await
            .map_err(|error| ModuleBuildProtocolError::Persistence(error.to_string()))?;
        let backend =
            SupportedBackend::new(transaction.get_database_backend()).map_err(persistence_error)?;
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT request, request_hash, project_id, idempotency_key, attempt, result, result_hash, status, revision, execution_claim_id, settled_claim_id, lease_expires_at, claimed_at, completed_at, {} AS observed_at FROM module_build_requests WHERE request_id = {} AND tenant_id = {}",
                    backend.lease_now_sql(),
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                vec![backend.uuid_value(request_id), backend.uuid_value(tenant_id)],
            ))
            .await
            .map_err(persistence_error)?
            .ok_or(ModuleBuildProtocolError::UnknownRequest)?;
        let completed = read_completed_build(&row, backend, tenant_id, request_id)?;
        transaction.commit().await.map_err(persistence_error)?;
        Ok(completed)
    }

    /// Admit one first execution through the owner claim. A
    /// redelivery may only query the existing worker receipt; never call the
    /// execution RPC for an unresolved claim, even on a different replica.
    pub async fn dispatch_queued<W>(
        &self,
        tenant_id: Uuid,
        request_id: Uuid,
        project_id: &str,
        attempt: u32,
        worker: &W,
    ) -> Result<ModuleBuildResultRecord, ModuleBuildProtocolError>
    where
        W: ModuleBuildWorker + ?Sized,
    {
        match self
            .claim_queued(tenant_id, request_id, project_id, attempt)
            .await
        {
            Ok(ModuleBuildClaimedRequest { request, claim }) => {
                let fence = claim.worker_fence(&request)?;
                let result = worker.execute_build(request, fence).await.map_err(|_| {
                    tracing::warn!(%request_id, %tenant_id, "module build outcome unresolved; no redispatch permitted");
                    ModuleBuildProtocolError::ReconciliationRequired
                })?;
                self.record_result(&claim, result).await
            }
            Err(
                ModuleBuildProtocolError::ExecutionInProgress
                | ModuleBuildProtocolError::ReconciliationRequired,
            ) => {
                let (ModuleBuildClaimedRequest { request, claim }, state) = self
                    .recovery_claim(tenant_id, request_id, project_id, attempt)
                    .await?;
                let fence = claim.worker_fence(&request)?;
                let result = match worker.recover_completed(request, fence).await {
                    Ok(result) => result,
                    Err(ModuleBuildProtocolError::ReconciliationRequired)
                        if state == ModuleBuildObligationState::LiveClaim =>
                    {
                        return Err(ModuleBuildProtocolError::ExecutionInProgress);
                    }
                    Err(error) => return Err(error),
                };
                self.record_result(&claim, result).await
            }
            Err(error) => Err(error),
        }
    }
}

#[async_trait]
impl ModuleBuildResultReader for SeaOrmModuleBuildService {
    async fn load_completed(
        &self,
        tenant_id: Uuid,
        request_id: Uuid,
    ) -> Result<ModuleBuildCompletedResult, ModuleBuildProtocolError> {
        SeaOrmModuleBuildService::load_completed(self, tenant_id, request_id).await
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
        validate_text(&self.context.trace_id)?;
        validate_text(&self.project_id)?;
        if !is_valid_module_slug(&self.expected_module_slug) {
            return Err(ModuleBuildProtocolError::InvalidRequest);
        }
        validate_text(&self.expected_version)?;
        validate_text(&self.runtime_abi)?;
        validate_text(&self.wit.world)?;
        validate_text(&self.wit.version)?;
        validate_text(&self.toolchain.rust_toolchain)?;
        validate_text(&self.toolchain.component_target)?;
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
pub(crate) fn valid_parent_release_lineage(
    parent_release: &Option<ArtifactReleaseRef>,
    slug: &str,
    version: &str,
    source_digest: &str,
) -> bool {
    match parent_release {
        None => true,
        Some(parent) => {
            parent.validate().is_ok()
                && parent.slug == slug
                && parent.digest != source_digest
                && Version::parse(version)
                    .ok()
                    .zip(Version::parse(&parent.version).ok())
                    .is_some_and(|(child, predecessor)| child > predecessor)
        }
    }
}

impl ModuleBuildExecutionClaim {
    fn worker_fence(
        &self,
        request: &ModuleBuildRequest,
    ) -> Result<ModuleBuildExecutionFence, ModuleBuildProtocolError> {
        self.validate()?;
        let fence = ModuleBuildExecutionFence {
            claim_id: self.claim_id,
            revision: self.revision,
            tenant_id: self.tenant_id,
            request_id: self.request_id,
            attempt: request.attempt,
        };
        fence.validate_against(request)?;
        Ok(fence)
    }

    fn validate(&self) -> Result<(), ModuleBuildProtocolError> {
        if self.tenant_id.is_nil()
            || self.request_id.is_nil()
            || self.claim_id.is_nil()
            || self.revision <= 1
        {
            return Err(ModuleBuildProtocolError::ExecutionClaimConflict);
        }
        Ok(())
    }
}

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
            || self.wall_clock_ms > MAX_WALL_CLOCK_MS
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

pub(crate) fn validate_build_scenario(
    scenario: &ModuleBuildScenario,
) -> Result<(), ModuleBuildProtocolError> {
    if scenario.source_path.is_empty()
        || scenario.source_path.len() > MAX_BUILD_REFERENCE_BYTES
        || scenario.source_path.starts_with('/')
        || scenario.source_path.starts_with('\\')
        || scenario.source_path.contains('\\')
        || scenario
            .source_path
            .split('/')
            .any(|segment| segment.is_empty() || matches!(segment, "." | ".."))
        || !valid_digest(&scenario.digest)
    {
        return Err(ModuleBuildProtocolError::InvalidRequest);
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

fn validate_text(value: &str) -> Result<(), ModuleBuildProtocolError> {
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

struct ExistingSubmission {
    request_id: Uuid,
    request_hash: String,
    revision: u64,
}

async fn existing_submission<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    project_id: &str,
    idempotency_key: &str,
) -> Result<Option<ExistingSubmission>, ModuleBuildProtocolError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(persistence_error)?;
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request_id, request, request_hash, project_id, idempotency_key, attempt, revision FROM module_build_requests \
                 WHERE tenant_id = {} AND project_id = {} AND idempotency_key = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            vec![
                backend.uuid_value(tenant_id),
                project_id.to_owned().into(),
                idempotency_key.to_owned().into(),
            ],
        ))
        .await
        .map_err(persistence_error)?;
    row.map(|row| {
        let request_id = uuid_from_row(&row, "request_id", backend).map_err(persistence_error)?;
        read_build_request(&row, tenant_id, request_id)?;
        Ok(ExistingSubmission {
            request_id,
            request_hash: row.try_get("", "request_hash").map_err(persistence_error)?,
            revision: build_revision_from_row(&row)?,
        })
    })
    .transpose()
}

fn validate_build_inventory_budget(max_rows: u32) -> Result<(), ModuleBuildProtocolError> {
    if max_rows == 0 || max_rows > MAX_BUILD_INVENTORY_ROWS {
        return Err(ModuleBuildProtocolError::Persistence(
            "module build inventory row budget must be in 1..=4096".to_string(),
        ));
    }
    Ok(())
}

/// Complete single-snapshot diagnostic read. Paging is not a way to
/// bypass this caller's total inventory budget.
async fn read_global_build_obligations(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    max_rows: u32,
) -> Result<Vec<ModuleBuildObligation>, ModuleBuildProtocolError> {
    let page = read_build_obligation_page(
        transaction,
        backend,
        InventorySelection::Page {
            after_request_id: None,
        },
        max_rows,
    )
    .await?;
    if page.next_after_request_id.is_some() {
        return Err(ModuleBuildProtocolError::Persistence(
            "module build inventory exceeds its row budget".to_string(),
        ));
    }
    Ok(page.entries)
}

#[derive(Clone, Copy)]
enum InventorySelection {
    Page { after_request_id: Option<Uuid> },
    Exact { tenant_id: Uuid, request_id: Uuid },
}

/// One owner query and decoder for bounded diagnostics and complete settlement
/// snapshots. SQL uses only typed identities and the existing request-ID key.
async fn read_build_obligation_page(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    selection: InventorySelection,
    max_rows: u32,
) -> Result<ModuleBuildObligationPage, ModuleBuildProtocolError> {
    let clock = match backend {
        SupportedBackend::Postgres => "statement_timestamp()",
        SupportedBackend::Sqlite => backend.now_sql(),
    };
    let (predicate, mut values) = match selection {
        InventorySelection::Page {
            after_request_id: None,
        } => (String::new(), Vec::new()),
        InventorySelection::Page {
            after_request_id: Some(after),
        } => (
            format!("WHERE request_id > {}", backend.placeholder(1)),
            vec![backend.uuid_value(after)],
        ),
        InventorySelection::Exact {
            tenant_id,
            request_id,
        } => (
            format!(
                "WHERE tenant_id = {} AND request_id = {}",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![
                backend.uuid_value(tenant_id),
                backend.uuid_value(request_id),
            ],
        ),
    };
    let limit = backend.placeholder(values.len() + 1);
    values.push(sea_orm::Value::BigInt(Some(i64::from(max_rows) + 1)));
    let rows = transaction
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT request_id, tenant_id, request, request_hash, project_id, idempotency_key,                  attempt, status, revision, result, result_hash, execution_claim_id, settled_claim_id,                  lease_expires_at, claimed_at, completed_at, {clock} AS observed_at                  FROM module_build_requests {predicate} ORDER BY request_id LIMIT {limit}"
            ),
            values,
        ))
        .await
        .map_err(persistence_error)?;
    let has_more = rows.len() > max_rows as usize;
    let mut entries = Vec::with_capacity(rows.len().min(max_rows as usize));
    let mut previous = match selection {
        InventorySelection::Page { after_request_id } => after_request_id,
        InventorySelection::Exact { .. } => None,
    };
    for row in rows.iter().take(max_rows as usize) {
        let request_id = backend
            .uuid_from_row(row, "request_id")
            .map_err(persistence_error)?;
        let tenant_id = backend
            .uuid_from_row(row, "tenant_id")
            .map_err(persistence_error)?;
        if request_id.is_nil() || tenant_id.is_nil() || previous.is_some_and(|id| id >= request_id)
        {
            return Err(ModuleBuildProtocolError::Persistence(
                "module build inventory has invalid or unordered request identity".into(),
            ));
        }
        // SQLite TEXT keys must have the same canonical ordering as the
        // typed UUID cursor. Alternate encodings cannot silently skip rows.
        if backend == SupportedBackend::Sqlite
            && (row
                .try_get::<String>("", "request_id")
                .map_err(persistence_error)?
                != request_id.to_string()
                || row
                    .try_get::<String>("", "tenant_id")
                    .map_err(persistence_error)?
                    != tenant_id.to_string())
        {
            return Err(ModuleBuildProtocolError::Persistence(
                "module build inventory key is noncanonical".into(),
            ));
        }
        if let InventorySelection::Exact {
            tenant_id: expected_tenant,
            request_id: expected_request,
        } = selection
            && (tenant_id != expected_tenant || request_id != expected_request)
        {
            return Err(ModuleBuildProtocolError::ExecutionClaimConflict);
        }
        previous = Some(request_id);
        let revision = build_revision_from_row(row)?;
        let observed_at = backend
            .datetime_from_row(row, "observed_at")
            .map_err(persistence_error)?;
        let observation = read_build_request(row, tenant_id, request_id).and_then(|request| {
            let state = classify_build_obligation(row, backend, &request)?;
            let execution_fence_digest =
                obligation_fence_digest(row, backend, &request, state, revision)?;
            Ok((state, execution_fence_digest, Some(request.attempt)))
        });
        let (state, execution_fence_digest, attempt) = match observation {
            Ok(observation) if observation.0 != ModuleBuildObligationState::InvalidEvidence => {
                observation
            }
            _ => (ModuleBuildObligationState::InvalidEvidence, None, None),
        };
        // Corrupt lifecycle evidence never turns into apparently trustworthy timestamps.
        let timestamp = |column| -> Result<_, ModuleBuildProtocolError> {
            if state == ModuleBuildObligationState::InvalidEvidence {
                Ok(None)
            } else {
                backend
                    .optional_datetime_from_row(row, column)
                    .map_err(persistence_error)
            }
        };
        entries.push(ModuleBuildObligation {
            tenant_id,
            request_id,
            revision,
            state,
            execution_fence_digest,
            attempt,
            observed_at,
            claimed_at: timestamp("claimed_at")?,
            lease_expires_at: timestamp("lease_expires_at")?,
            completed_at: timestamp("completed_at")?,
        });
    }
    let next_after_request_id = if has_more {
        Some(
            entries
                .last()
                .ok_or(ModuleBuildProtocolError::InvalidRequest)?
                .request_id,
        )
    } else {
        None
    };
    Ok(ModuleBuildObligationPage {
        entries,
        next_after_request_id,
    })
}

/// Validate both the immutable owner evidence and the persisted lifecycle shape.
fn classify_build_obligation(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
    request: &ModuleBuildRequest,
) -> Result<ModuleBuildObligationState, ModuleBuildProtocolError> {
    let revision = build_revision_from_row(row)?;
    let status: String = row.try_get("", "status").map_err(persistence_error)?;
    let claim_id = backend
        .optional_uuid_from_row(row, "execution_claim_id")
        .map_err(persistence_error)?;
    let settled_claim_id = backend
        .optional_uuid_from_row(row, "settled_claim_id")
        .map_err(persistence_error)?;
    let lease = backend
        .optional_datetime_from_row(row, "lease_expires_at")
        .map_err(persistence_error)?;
    let claimed = backend
        .optional_datetime_from_row(row, "claimed_at")
        .map_err(persistence_error)?;
    let completed = backend
        .optional_datetime_from_row(row, "completed_at")
        .map_err(persistence_error)?;
    let observed = backend
        .datetime_from_row(row, "observed_at")
        .map_err(persistence_error)?;
    let result: Option<serde_json::Value> = row.try_get("", "result").map_err(persistence_error)?;
    let hash: Option<String> = row.try_get("", "result_hash").map_err(persistence_error)?;
    match status.as_str() {
        "queued"
            if revision == 1
                && claim_id.is_none()
                && settled_claim_id.is_none()
                && lease.is_none()
                && claimed.is_none()
                && completed.is_none()
                && result.is_none()
                && hash.is_none() =>
        {
            Ok(ModuleBuildObligationState::Queued)
        }
        "running"
            if revision > 1
                && claim_id.is_some_and(|id| !id.is_nil())
                && settled_claim_id.is_none()
                && completed.is_none()
                && result.is_none()
                && hash.is_none() =>
        {
            match (claimed, lease) {
                (Some(claimed), Some(lease)) if lease > claimed => {
                    if lease > observed {
                        Ok(ModuleBuildObligationState::LiveClaim)
                    } else {
                        Ok(ModuleBuildObligationState::ExpiredClaim)
                    }
                }
                _ => Ok(ModuleBuildObligationState::InvalidEvidence),
            }
        }
        "completed"
            if revision > 2
                && claim_id.is_none()
                && settled_claim_id.is_none_or(|id| !id.is_nil())
                && lease.is_none()
                && matches!((claimed, completed), (Some(start), Some(end)) if end >= start) =>
        {
            read_build_result(row, request)?;
            Ok(ModuleBuildObligationState::Completed)
        }
        _ => Ok(ModuleBuildObligationState::InvalidEvidence),
    }
}

fn verify_settled_claim(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
    claim: &ModuleBuildExecutionClaim,
    revision: u64,
) -> Result<(), ModuleBuildProtocolError> {
    let stored = backend
        .optional_uuid_from_row(row, "settled_claim_id")
        .map_err(persistence_error)?
        .ok_or(ModuleBuildProtocolError::ReconciliationRequired)?;
    if stored != claim.claim_id || claim.revision.checked_add(1) != Some(revision) {
        return Err(ModuleBuildProtocolError::ExecutionClaimConflict);
    }
    Ok(())
}

fn obligation_fence_digest(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
    request: &ModuleBuildRequest,
    state: ModuleBuildObligationState,
    revision: u64,
) -> Result<Option<String>, ModuleBuildProtocolError> {
    let (column, revision) = match state {
        ModuleBuildObligationState::LiveClaim | ModuleBuildObligationState::ExpiredClaim => {
            ("execution_claim_id", revision)
        }
        ModuleBuildObligationState::Completed => (
            "settled_claim_id",
            revision
                .checked_sub(1)
                .ok_or(ModuleBuildProtocolError::ExecutionClaimConflict)?,
        ),
        _ => return Ok(None),
    };
    // Historical completed rows lack the old claim UUID. The validated
    // historical result remains readable, but cannot certify a claim replay.
    let Some(claim_id) = backend
        .optional_uuid_from_row(row, column)
        .map_err(persistence_error)?
    else {
        return Ok(None);
    };
    let fence = ModuleBuildExecutionFence {
        claim_id,
        revision,
        tenant_id: request
            .context
            .tenant_id
            .ok_or(ModuleBuildProtocolError::InvalidRequest)?,
        request_id: request.request_id,
        attempt: request.attempt,
    };
    fence.validate_against(request)?;
    Ok(Some(fence.protocol_digest()))
}

/// Canonical completed evidence decoder for both owner clients and the
/// transaction-bound promotion reader.
pub(crate) fn read_completed_build(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
    tenant_id: Uuid,
    request_id: Uuid,
) -> Result<ModuleBuildCompletedResult, ModuleBuildProtocolError> {
    let status: String = row.try_get("", "status").map_err(persistence_error)?;
    if status != "completed" {
        return Err(ModuleBuildProtocolError::NotCompleted);
    }
    let request = read_build_request(row, tenant_id, request_id)?;
    if classify_build_obligation(row, backend, &request)? != ModuleBuildObligationState::Completed {
        return Err(ModuleBuildProtocolError::InvalidResult);
    }
    let result = read_build_result(row, &request)?;
    let revision = build_revision_from_row(row)?;
    Ok(ModuleBuildCompletedResult {
        request,
        result,
        revision,
    })
}

/// Verify immutable request identity against the independently stored owner row.
fn read_build_request(
    row: &sea_orm::QueryResult,
    tenant_id: Uuid,
    request_id: Uuid,
) -> Result<ModuleBuildRequest, ModuleBuildProtocolError> {
    let request_json: serde_json::Value = row.try_get("", "request").map_err(persistence_error)?;
    let request: ModuleBuildRequest =
        serde_json::from_value(request_json).map_err(persistence_error)?;
    request.validate()?;
    let stored_hash: String = row.try_get("", "request_hash").map_err(persistence_error)?;
    let project_id: String = row.try_get("", "project_id").map_err(persistence_error)?;
    let idempotency_key: String = row
        .try_get("", "idempotency_key")
        .map_err(persistence_error)?;
    let attempt: i32 = row.try_get("", "attempt").map_err(persistence_error)?;
    if request.request_id != request_id
        || request.context.tenant_id != Some(tenant_id)
        || request.project_id != project_id
        || request.context.idempotency_key.to_string() != idempotency_key
        || i64::from(request.attempt) != i64::from(attempt)
        || build_request_hash(&request)? != stored_hash
    {
        return Err(ModuleBuildProtocolError::InvalidRequest);
    }
    Ok(request)
}

fn read_build_result(
    row: &sea_orm::QueryResult,
    request: &ModuleBuildRequest,
) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
    let result_json: Option<serde_json::Value> =
        row.try_get("", "result").map_err(persistence_error)?;
    let result: ModuleBuildResult =
        serde_json::from_value(result_json.ok_or(ModuleBuildProtocolError::InvalidResult)?)
            .map_err(persistence_error)?;
    result.validate_against(request)?;
    let stored_hash: Option<String> = row.try_get("", "result_hash").map_err(persistence_error)?;
    if stored_hash.as_deref() != Some(build_result_hash(&result)?.as_str())
        || (matches!(&result.outcome, ModuleBuildOutcome::Succeeded)
            && result.publication.is_none())
    {
        return Err(ModuleBuildProtocolError::InvalidResult);
    }
    Ok(result)
}

fn build_request_hash(request: &ModuleBuildRequest) -> Result<String, ModuleBuildProtocolError> {
    crate::idempotency::semantic_request_digest(request)
        .map_err(|error| ModuleBuildProtocolError::Persistence(error.to_string()))
}

fn build_result_hash(result: &ModuleBuildResult) -> Result<String, ModuleBuildProtocolError> {
    let serialized = serde_json::to_vec(result)
        .map_err(|error| ModuleBuildProtocolError::Persistence(error.to_string()))?;
    Ok(crate::trust::sha256_digest(&serialized))
}

fn build_outcome_name(outcome: &ModuleBuildOutcome) -> &'static str {
    match outcome {
        ModuleBuildOutcome::Succeeded => "succeeded",
        ModuleBuildOutcome::Failed(_) => "failed",
        ModuleBuildOutcome::Cancelled => "cancelled",
        ModuleBuildOutcome::Nondeterministic => "nondeterministic",
    }
}

fn validate_delivery_identity(
    tenant_id: Uuid,
    request_id: Uuid,
    project_id: &str,
    attempt: u32,
) -> Result<(), ModuleBuildProtocolError> {
    if tenant_id.is_nil() || request_id.is_nil() || attempt == 0 {
        return Err(ModuleBuildProtocolError::InvalidRequest);
    }
    validate_text(project_id)
}

fn validate_delivery_request(
    request: &ModuleBuildRequest,
    project_id: &str,
    attempt: u32,
) -> Result<(), ModuleBuildProtocolError> {
    if request.project_id != project_id || request.attempt != attempt {
        return Err(ModuleBuildProtocolError::InvalidRequest);
    }
    Ok(())
}

async fn build_delivery_row<C: ConnectionTrait>(
    transaction: &C,
    backend: SupportedBackend,
    tenant_id: Uuid,
    request_id: Uuid,
) -> Result<sea_orm::QueryResult, ModuleBuildProtocolError> {
    transaction.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT request, request_hash, project_id, idempotency_key, attempt, status, revision, result, result_hash, execution_claim_id, settled_claim_id, lease_expires_at, claimed_at, completed_at, {} AS observed_at FROM module_build_requests WHERE request_id = {} AND tenant_id = {}{}",
            backend.lease_now_sql(), backend.placeholder(1), backend.placeholder(2), result_lock_clause(backend),
        ),
        vec![backend.uuid_value(request_id), backend.uuid_value(tenant_id)],
    )).await.map_err(persistence_error)?.ok_or(ModuleBuildProtocolError::UnknownRequest)
}

fn result_lock_clause(backend: SupportedBackend) -> &'static str {
    match backend {
        SupportedBackend::Postgres => " FOR UPDATE",
        SupportedBackend::Sqlite => "",
    }
}

fn build_claim_expiry_expression(backend: SupportedBackend) -> String {
    match backend {
        SupportedBackend::Postgres => {
            format!(
                "{} + INTERVAL '{BUILD_CLAIM_LEASE_SECONDS} seconds'",
                backend.lease_now_sql()
            )
        }
        SupportedBackend::Sqlite => {
            format!(
                "strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '+{BUILD_CLAIM_LEASE_SECONDS} seconds')"
            )
        }
    }
}

fn build_revision_from_row(row: &sea_orm::QueryResult) -> Result<u64, ModuleBuildProtocolError> {
    let revision: i64 = row.try_get("", "revision").map_err(persistence_error)?;
    u64::try_from(revision)
        .ok()
        .filter(|revision| *revision > 0)
        .ok_or_else(|| {
            ModuleBuildProtocolError::Persistence(
                "module build request contains an invalid revision".to_string(),
            )
        })
}

fn next_build_revision(revision: u64) -> Result<u64, ModuleBuildProtocolError> {
    revision.checked_add(1).ok_or_else(|| {
        ModuleBuildProtocolError::Persistence(
            "module build request revision overflowed".to_string(),
        )
    })
}

fn persistence_error(error: impl std::fmt::Display) -> ModuleBuildProtocolError {
    ModuleBuildProtocolError::Persistence(error.to_string())
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum ModuleBuildProtocolError {
    #[error("module build request is invalid")]
    InvalidRequest,
    #[error("module build digest is invalid")]
    InvalidDigest,
    #[error("module build reference is invalid")]
    InvalidReference,
    #[error("module build dependency policy is invalid")]
    InvalidDependencyPolicy,
    #[error("module build resource limits are invalid")]
    InvalidLimits,
    #[error("module build network policy is invalid")]
    InvalidNetworkPolicy,
    #[error("module build validation profiles are invalid")]
    InvalidValidationProfiles,
    #[error("module build worker result is inconsistent with its request")]
    InvalidResult,
    #[error("module build idempotency key was reused for a different request")]
    IdempotencyConflict,
    #[error("module build request does not exist in the tenant scope")]
    UnknownRequest,
    #[error("module build request is no longer queued")]
    NotQueued,
    #[error("module build request is already executing under a live claim")]
    ExecutionInProgress,
    #[error("module build execution outcome requires reconciliation")]
    ReconciliationRequired,
    #[error("module build execution claim is stale or does not own the request")]
    ExecutionClaimConflict,
    #[error("module build request is not completed")]
    NotCompleted,
    #[error("module build request already has a different terminal result")]
    ResultConflict,
    #[error("module build transport failed: {0}")]
    Transport(String),
    #[error("module build persistence failed: {0}")]
    Persistence(String),
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use rustok_sandbox::{LocalSandboxScenarioComparison, LocalSandboxScenarioResult};
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};

    use super::*;

    struct NoopEventWriter;

    #[async_trait]
    impl rustok_outbox::TransactionalEventWriter for NoopEventWriter {
        async fn write_event(
            &self,
            _transaction: &sea_orm::DatabaseTransaction,
            _envelope: rustok_events::EventEnvelope,
        ) -> rustok_core::Result<()> {
            Ok(())
        }
    }

    #[derive(Clone, Default)]
    struct CapturingEventWriter {
        events: Arc<Mutex<Vec<rustok_events::EventEnvelope>>>,
    }

    #[async_trait]
    impl rustok_outbox::TransactionalEventWriter for CapturingEventWriter {
        async fn write_event(
            &self,
            _transaction: &sea_orm::DatabaseTransaction,
            envelope: rustok_events::EventEnvelope,
        ) -> rustok_core::Result<()> {
            self.events
                .lock()
                .expect("capturing event writer lock")
                .push(envelope);
            Ok(())
        }
    }

    async fn build_service() -> SeaOrmModuleBuildService {
        build_service_with_event_writer(Arc::new(NoopEventWriter)).await
    }

    async fn build_service_with_event_writer(
        event_writer: Arc<dyn rustok_outbox::TransactionalEventWriter>,
    ) -> SeaOrmModuleBuildService {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        crate::migrations::m20260716_000012_module_build_requests::Migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("historical build-request schema");
        crate::migrations::m20260822_000044_module_build_execution_claims::Migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("execution-claim schema");
        crate::migrations::m20261224_000352_module_build_execution_fence::Migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("execution fence schema");
        crate::migrations::m20261225_000353_module_build_settlement::Migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("settlement schema");
        SeaOrmModuleBuildService::with_infrastructure(
            database,
            ControlPlaneInfrastructure::default().with_transactional_event_writer(event_writer),
        )
    }

    // Simulate preexisting corruption/privileged intervention even though
    // the ordinary owner SQL writer can no longer perform these mutations.
    async fn permit_corrupt_fixture(service: &SeaOrmModuleBuildService) {
        service
            .db
            .execute_unprepared("DROP TRIGGER module_build_settlement_guard")
            .await
            .expect("fixture-only corruption injection");
    }

    fn digest(marker: char) -> String {
        format!("sha256:{}", marker.to_string().repeat(64))
    }

    fn request() -> ModuleBuildRequest {
        ModuleBuildRequest {
            protocol_version: MODULE_BUILD_PROTOCOL_VERSION,
            request_id: Uuid::new_v4(),
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: Some(Uuid::new_v4()),
                trace_id: "trace-1".to_string(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            project_id: "project:sample".to_string(),
            source: ModuleBuildSource {
                digest: digest('a'),
                reference: format!("cas://{}", digest('a')),
            },
            scenario: ModuleBuildScenario {
                source_path: "tests/sandbox-scenario.json".to_string(),
                digest: digest('c'),
            },
            expected_module_slug: "sample_module".to_string(),
            expected_version: "1.0.0".to_string(),
            parent_release: None,
            runtime_abi: MODULE_BUILD_RUNTIME_ABI.to_string(),
            wit: ModuleBuildWitContract {
                world: MODULE_BUILD_WIT_WORLD.to_string(),
                version: MODULE_BUILD_WIT_VERSION.to_string(),
            },
            toolchain: ModuleBuildToolchain {
                rust_toolchain: "1.100.1".to_string(),
                component_target: MODULE_BUILD_COMPONENT_TARGET.to_string(),
            },
            authoring: ModuleBuildAuthoring {
                sdk_version: "1.0.0".to_string(),
                template_version: "1.0.0".to_string(),
            },
            dependency_policy: ModuleBuildDependencyPolicy {
                lock_digest: digest('b'),
                allowed_registries: vec!["https://crates.io".to_string()],
                allow_git_dependencies: false,
                allow_build_scripts: false,
                allow_native_links: false,
            },
            limits: ModuleBuildLimits {
                cpu_cores: 2,
                memory_bytes: 512 * 1024 * 1024,
                disk_bytes: 2 * 1024 * 1024 * 1024,
                process_limit: 32,
                output_bytes: 1024 * 1024,
                wall_clock_ms: 300_000,
            },
            network_policy: ModuleBuildNetworkPolicy::Denied,
            validation_profiles: vec![
                ModuleBuildValidationProfile::Check,
                ModuleBuildValidationProfile::Test,
            ],
            attempt: 1,
        }
    }

    fn cancelled_result(request: &ModuleBuildRequest) -> ModuleBuildResult {
        ModuleBuildResult {
            protocol_version: request.protocol_version,
            request_id: request.request_id,
            tenant_id: request.context.tenant_id.expect("validated tenant"),
            attempt: request.attempt,
            outcome: ModuleBuildOutcome::Cancelled,
            source_digest: request.source.digest.clone(),
            dependency_lock_digest: request.dependency_policy.lock_digest.clone(),
            toolchain_digest: request.toolchain.protocol_digest(),
            wit_digest: request.wit.protocol_digest(),
            component_digest: None,
            sbom_digest: None,
            provenance_digest: None,
            component_interface: None,
            evidence: ModuleBuildEvidence {
                log_reference: request.source.reference.clone(),
                policy_report_reference: request.source.reference.clone(),
                validation_results: Vec::new(),
                scenario_comparison: None,
                diagnostics: Vec::new(),
            },
            publication: None,
            metrics: ModuleBuildMetrics {
                duration_ms: 1,
                peak_memory_bytes: 1,
                output_bytes: 1,
            },
            retryable: false,
            next_action: ModuleBuildNextAction::None,
        }
    }

    #[tokio::test]
    async fn execution_claim_serializes_workers_and_replays_one_terminal_result() {
        let service = build_service().await;
        let request = request();
        let tenant_id = request.context.tenant_id.expect("tenant");
        let submitted = service.submit(request.clone()).await.expect("submit");
        assert_eq!(submitted.revision, 1);

        let claimed = service
            .claim_queued(
                tenant_id,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .expect("claim queued request");
        assert_eq!(claimed.claim.revision, 2);
        assert!(matches!(
            service
                .claim_queued(
                    tenant_id,
                    request.request_id,
                    &request.project_id,
                    request.attempt
                )
                .await,
            Err(ModuleBuildProtocolError::ExecutionInProgress)
        ));

        let result = cancelled_result(&claimed.request);
        let recorded = service
            .record_result(&claimed.claim, result.clone())
            .await
            .expect("record terminal result");
        assert!(recorded.created);
        assert_eq!(recorded.revision, 3);

        let replay = service
            .record_result(&claimed.claim, result)
            .await
            .expect("replay terminal result");
        assert!(!replay.created);
        assert_eq!(replay.revision, 3);
        assert!(matches!(
            service
                .claim_queued(
                    tenant_id,
                    request.request_id,
                    &request.project_id,
                    request.attempt
                )
                .await,
            Err(ModuleBuildProtocolError::NotQueued)
        ));
        assert_eq!(
            service
                .load_completed(tenant_id, request.request_id)
                .await
                .expect("completed result")
                .revision,
            3
        );
    }

    #[tokio::test]
    async fn terminal_replay_requires_original_claim_and_inventory_retains_fence_digest() {
        let events = CapturingEventWriter::default();
        let service = build_service_with_event_writer(Arc::new(events.clone())).await;
        let request = request();
        let tenant_id = request.context.tenant_id.unwrap();
        service.submit(request.clone()).await.unwrap();
        assert!(
            service.inspect_global_obligations(1).await.unwrap()[0]
                .execution_fence_digest
                .is_none()
        );
        let claimed = service
            .claim_queued(
                tenant_id,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .unwrap();
        let digest = claimed
            .claim
            .worker_fence(&request)
            .unwrap()
            .protocol_digest();
        assert_eq!(
            service.inspect_global_obligations(1).await.unwrap()[0]
                .execution_fence_digest
                .as_deref(),
            Some(digest.as_str())
        );
        let result = cancelled_result(&request);
        assert!(
            service
                .record_result(&claimed.claim, result.clone())
                .await
                .unwrap()
                .created
        );
        let inventory = service.inspect_global_obligations(1).await.unwrap();
        assert_eq!(inventory[0].state, ModuleBuildObligationState::Completed);
        assert_eq!(
            inventory[0].execution_fence_digest.as_deref(),
            Some(digest.as_str())
        );
        let mut foreign = claimed.claim.clone();
        foreign.claim_id = Uuid::new_v4();
        assert!(matches!(
            service.record_result(&foreign, result.clone()).await,
            Err(ModuleBuildProtocolError::ExecutionClaimConflict)
        ));
        foreign = claimed.claim.clone();
        foreign.revision += 1;
        assert!(matches!(
            service.record_result(&foreign, result.clone()).await,
            Err(ModuleBuildProtocolError::ExecutionClaimConflict)
        ));
        assert!(
            !service
                .record_result(&claimed.claim, result.clone())
                .await
                .unwrap()
                .created
        );
        assert_eq!(events.events.lock().unwrap().len(), 2);
        // An already completed historical row can still supply its original
        // validated outcome, but absent claim identity can never attest replay.
        permit_corrupt_fixture(&service).await;
        service
            .db
            .execute_unprepared("UPDATE module_build_requests SET settled_claim_id=NULL")
            .await
            .unwrap();
        assert_eq!(
            service
                .load_completed(tenant_id, request.request_id)
                .await
                .unwrap()
                .result,
            result
        );
        assert!(matches!(
            service.record_result(&claimed.claim, result).await,
            Err(ModuleBuildProtocolError::ReconciliationRequired)
        ));
        assert!(
            service.inspect_global_obligations(1).await.unwrap()[0]
                .execution_fence_digest
                .is_none()
        );
        assert_eq!(events.events.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn completion_rejects_rewritten_terminal_row_before_publishing_event() {
        let events = CapturingEventWriter::default();
        let service = build_service_with_event_writer(Arc::new(events.clone())).await;
        let request = request();
        let tenant = request.context.tenant_id.unwrap();
        service.submit(request.clone()).await.unwrap();
        let claimed = service
            .claim_queued(
                tenant,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .unwrap();
        permit_corrupt_fixture(&service).await;
        service.db.execute_unprepared(&format!(
            "CREATE TRIGGER rewrite_terminal_fixture AFTER UPDATE ON module_build_requests
             WHEN OLD.status='running' AND NEW.status='completed'
             BEGIN UPDATE module_build_requests SET result_hash='{}' WHERE request_id=NEW.request_id; END",
            digest('2')
        )).await.unwrap();
        let result = cancelled_result(&request);
        assert!(
            service
                .record_result(&claimed.claim, result.clone())
                .await
                .is_err()
        );
        assert_eq!(events.events.lock().unwrap().len(), 1);
        assert_eq!(
            service.inspect_global_obligations(1).await.unwrap()[0].state,
            ModuleBuildObligationState::LiveClaim
        );
        service
            .db
            .execute_unprepared("DROP TRIGGER rewrite_terminal_fixture")
            .await
            .unwrap();
        assert!(
            service
                .record_result(&claimed.claim, result)
                .await
                .unwrap()
                .created
        );
        assert_eq!(events.events.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn sqlite_settlement_fence_rejects_pending_and_corrupt_evidence() {
        let service = build_service().await;
        let tx = service.db.begin().await.expect("transaction");
        SeaOrmModuleBuildService::verify_global_settlement_in_tx(&tx, 1)
            .await
            .expect("empty queue");
        tx.commit().await.expect("commit");

        let request = request();
        let tenant_id = request.context.tenant_id.expect("tenant");
        service.submit(request.clone()).await.expect("submit");
        let tx = service.db.begin().await.expect("transaction");
        assert!(matches!(
            SeaOrmModuleBuildService::verify_global_settlement_in_tx(&tx, 1).await,
            Err(ModuleBuildSettlementError::Unsettled {
                state: ModuleBuildObligationState::Queued, request_id, ..
            }) if request_id == request.request_id
        ));
        tx.rollback().await.expect("rollback");

        let claim = service
            .claim_queued(
                tenant_id,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .expect("claim");
        let tx = service.db.begin().await.expect("transaction");
        assert!(matches!(
            SeaOrmModuleBuildService::verify_global_settlement_in_tx(&tx, 1).await,
            Err(ModuleBuildSettlementError::Unsettled {
                state: ModuleBuildObligationState::LiveClaim,
                ..
            })
        ));
        tx.rollback().await.expect("rollback");
        service
            .record_result(&claim.claim, cancelled_result(&request))
            .await
            .expect("complete");

        let tx = service.db.begin().await.expect("transaction");
        SeaOrmModuleBuildService::verify_global_settlement_in_tx(&tx, 1)
            .await
            .expect("terminal record");
        tx.rollback().await.expect("rollback");

        permit_corrupt_fixture(&service).await;
        service
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_build_requests SET result = ?1 WHERE request_id = ?2",
                [
                    sea_orm::Value::Json(Some(Box::new(serde_json::json!({})))),
                    SupportedBackend::Sqlite.uuid_value(request.request_id),
                ],
            ))
            .await
            .expect("corrupt terminal evidence");
        let tx = service.db.begin().await.expect("transaction");
        assert!(matches!(
            SeaOrmModuleBuildService::verify_global_settlement_in_tx(&tx, 1).await,
            Err(ModuleBuildSettlementError::Unsettled {
                state: ModuleBuildObligationState::InvalidEvidence,
                ..
            })
        ));
        tx.rollback().await.expect("rollback");
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_settlement_fence_excludes_queue_writers_and_stale_snapshots() {
        use sea_orm::IsolationLevel;
        use std::time::Duration;

        async fn transaction(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
            let tx = crate::backend::begin_fenced_transaction(db)
                .await
                .expect("transaction");
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .expect("search path");
            tx
        }

        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .expect("database");
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("module_build_fence_test_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .expect("schema");
        let setup = transaction(&db, &schema).await;
        crate::migrations::m20260716_000012_module_build_requests::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .expect("queue");
        crate::migrations::m20260822_000044_module_build_execution_claims::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .expect("claims");
        crate::migrations::m20261224_000352_module_build_execution_fence::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .expect("execution fence");
        crate::migrations::m20261225_000353_module_build_settlement::Migration
            .up(&SchemaManager::new(&setup))
            .await
            .expect("settlement");
        setup.commit().await.expect("setup commit");

        // A row-locking reader must conflict too, before it can upgrade
        // its relation lock and attempt to claim or complete a request.
        for mode in ["ROW SHARE", "ROW EXCLUSIVE"] {
            let writer = transaction(&db, &schema).await;
            writer
                .execute_unprepared(&format!("LOCK TABLE module_build_requests IN {mode} MODE"))
                .await
                .expect("writer admission");
            let settlement = transaction(&db, &schema).await;
            assert!(
                tokio::time::timeout(
                    Duration::from_secs(2),
                    SeaOrmModuleBuildService::verify_global_settlement_in_tx(&settlement, 1),
                )
                .await
                .expect("settlement must not wait")
                .is_err()
            );
            settlement.rollback().await.expect("rollback");
            writer.rollback().await.expect("rollback");
        }

        let stale = db
            .begin_with_config(Some(IsolationLevel::RepeatableRead), None)
            .await
            .expect("stale transaction");
        stale
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .expect("search path");
        assert!(matches!(
            SeaOrmModuleBuildService::verify_global_settlement_in_tx(&stale, 1).await,
            Err(ModuleBuildSettlementError::IncompleteVisibility)
        ));
        stale.rollback().await.expect("rollback");

        let settlement = transaction(&db, &schema).await;
        SeaOrmModuleBuildService::verify_global_settlement_in_tx(&settlement, 1)
            .await
            .expect("empty queue fenced");
        for mode in ["ROW SHARE", "ROW EXCLUSIVE"] {
            let writer = transaction(&db, &schema).await;
            assert!(
                writer
                    .execute_unprepared(&format!(
                        "LOCK TABLE module_build_requests IN {mode} MODE NOWAIT"
                    ))
                    .await
                    .is_err()
            );
            writer.rollback().await.expect("rollback");
        }
        settlement.commit().await.expect("release fence");

        let writer = transaction(&db, &schema).await;
        writer
            .execute_unprepared("LOCK TABLE module_build_requests IN ROW EXCLUSIVE MODE NOWAIT")
            .await
            .expect("released fence");
        writer.rollback().await.expect("rollback");
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .expect("cleanup");
    }

    #[tokio::test]
    async fn global_inventory_distinguishes_obligations_and_rejects_truncation() {
        let service = build_service().await;
        let queued = request();
        let live = request();
        let expired = request();
        let completed = request();
        let corrupt = request();
        for request in [&queued, &live, &expired, &completed, &corrupt] {
            service.submit(request.clone()).await.expect("submit");
        }
        for request in [&live, &expired, &completed, &corrupt] {
            let claim = service
                .claim_queued(
                    request.context.tenant_id.expect("tenant"),
                    request.request_id,
                    &request.project_id,
                    request.attempt,
                )
                .await
                .expect("claim");
            if request.request_id == completed.request_id
                || request.request_id == corrupt.request_id
            {
                service
                    .record_result(&claim.claim, cancelled_result(request))
                    .await
                    .expect("complete");
            }
        }
        service.db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_build_requests SET claimed_at = datetime('now', '-2 seconds'), lease_expires_at = datetime('now', '-1 second') WHERE request_id = ?1",
            [SupportedBackend::Sqlite.uuid_value(expired.request_id)],
        )).await.expect("expire claim");
        permit_corrupt_fixture(&service).await;
        service
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_build_requests SET result = ?1 WHERE request_id = ?2",
                [
                    sea_orm::Value::Json(Some(Box::new(serde_json::json!({})))),
                    SupportedBackend::Sqlite.uuid_value(corrupt.request_id),
                ],
            ))
            .await
            .expect("corrupt terminal evidence");
        let inventory = service
            .inspect_global_obligations(5)
            .await
            .expect("complete inventory");
        assert_eq!(inventory.len(), 5);
        for (request, state) in [
            (&queued, ModuleBuildObligationState::Queued),
            (&live, ModuleBuildObligationState::LiveClaim),
            (&expired, ModuleBuildObligationState::ExpiredClaim),
            (&completed, ModuleBuildObligationState::Completed),
            (&corrupt, ModuleBuildObligationState::InvalidEvidence),
        ] {
            assert!(
                inventory
                    .iter()
                    .any(|entry| entry.request_id == request.request_id
                        && Some(entry.tenant_id) == request.context.tenant_id
                        && entry.state == state)
            );
        }
        assert!(service.inspect_global_obligations(4).await.is_err());
        assert!(service.inspect_global_obligations(0).await.is_err());
        assert!(
            service
                .inspect_global_obligations(MAX_BUILD_INVENTORY_ROWS + 1)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn build_obligation_pages_are_bounded_and_exact_lookup_never_proves_settlement() {
        let service = build_service().await;
        let mut initial = Vec::new();
        for id in [10, 20, 30] {
            let mut row = request();
            row.request_id = Uuid::from_u128(id);
            service.submit(row.clone()).await.unwrap();
            initial.push(row);
        }
        let live = &initial[1];
        let tenant = live.context.tenant_id.unwrap();
        let claim = service
            .claim_queued(tenant, live.request_id, &live.project_id, live.attempt)
            .await
            .unwrap();
        let fence_digest = claim.claim.worker_fence(live).unwrap().protocol_digest();
        let first = service
            .inspect_build_obligation_page(None, 2)
            .await
            .unwrap();
        assert_eq!(
            first
                .entries
                .iter()
                .map(|entry| entry.request_id)
                .collect::<Vec<_>>(),
            vec![initial[0].request_id, live.request_id]
        );
        assert_eq!(first.next_after_request_id, Some(live.request_id));
        let diagnostic = &first.entries[1];
        assert_eq!(diagnostic.state, ModuleBuildObligationState::LiveClaim);
        assert_eq!(diagnostic.attempt, Some(live.attempt));
        assert_eq!(
            diagnostic.execution_fence_digest.as_deref(),
            Some(fence_digest.as_str())
        );
        assert!(diagnostic.claimed_at.is_some());
        assert!(diagnostic.lease_expires_at.is_some());
        assert!(diagnostic.completed_at.is_none());
        assert!(service.inspect_global_obligations(2).await.is_err());
        assert!(matches!(
            service
                .inspect_build_obligation(Uuid::new_v4(), live.request_id)
                .await,
            Err(ModuleBuildProtocolError::UnknownRequest)
        ));
        let exact = service
            .inspect_build_obligation(tenant, live.request_id)
            .await
            .unwrap();
        assert_eq!(
            exact.execution_fence_digest,
            diagnostic.execution_fence_digest
        );
        assert_eq!(exact.request_id, diagnostic.request_id);
        let mut behind_cursor = request();
        behind_cursor.request_id = Uuid::from_u128(5);
        service.submit(behind_cursor.clone()).await.unwrap();
        let next = service
            .inspect_build_obligation_page(first.next_after_request_id, 2)
            .await
            .unwrap();
        assert_eq!(next.entries.len(), 1);
        assert_eq!(next.entries[0].request_id, initial[2].request_id);
        assert!(next.next_after_request_id.is_none());
        // A later observation can have new keys behind a previous cursor.
        assert_eq!(
            service
                .inspect_build_obligation_page(None, 1)
                .await
                .unwrap()
                .entries[0]
                .request_id,
            behind_cursor.request_id
        );
        for (after, limit) in [
            (None, 0),
            (None, MAX_BUILD_INVENTORY_ROWS + 1),
            (Some(Uuid::nil()), 1),
        ] {
            assert!(
                service
                    .inspect_build_obligation_page(after, limit)
                    .await
                    .is_err()
            );
        }
        let tx = service.db.begin().await.unwrap();
        assert!(
            SeaOrmModuleBuildService::verify_global_settlement_in_tx(&tx, 2)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        permit_corrupt_fixture(&service).await;
        service
            .db
            .execute_unprepared(&format!(
                "UPDATE module_build_requests SET request='{{}}' WHERE request_id='{}'",
                live.request_id
            ))
            .await
            .unwrap();
        let invalid = service
            .inspect_build_obligation(tenant, live.request_id)
            .await
            .unwrap();
        assert_eq!(invalid.state, ModuleBuildObligationState::InvalidEvidence);
        assert!(invalid.execution_fence_digest.is_none());
        assert!(invalid.attempt.is_none());
        assert!(invalid.claimed_at.is_none());
        assert!(invalid.lease_expires_at.is_none());
    }

    #[tokio::test]
    async fn build_obligation_diagnostic_survives_history_above_total_budget() {
        let service = build_service().await;
        let tenant = Uuid::new_v4();
        // Invalid fixture payloads are sufficient to prove that history
        // cannot hide unresolved evidence. Use the actual owner schema.
        service.db.execute_unprepared(&format!(
            "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<4100)
             INSERT INTO module_build_requests
                 (request_id,tenant_id,project_id,idempotency_key,request_hash,request,attempt,revision,status,created_at)
             SELECT printf('00000000-0000-0000-0000-%012x', n), '{tenant}', 'project', printf('%d',n), '{}', '{{}}', 1, 1, 'queued', CURRENT_TIMESTAMP FROM ids",
            digest('a')
        )).await.unwrap();
        assert!(
            service
                .inspect_global_obligations(MAX_BUILD_INVENTORY_ROWS)
                .await
                .is_err()
        );
        let page = service
            .inspect_build_obligation_page(
                Some(Uuid::from_u128(u128::from(MAX_BUILD_INVENTORY_ROWS))),
                5,
            )
            .await
            .unwrap();
        assert_eq!(page.entries.len(), 4);
        assert_eq!(page.entries[0].request_id, Uuid::from_u128(4097));
        assert_eq!(page.entries[3].request_id, Uuid::from_u128(4100));
        assert!(
            page.entries
                .iter()
                .all(|entry| entry.state == ModuleBuildObligationState::InvalidEvidence)
        );
        assert!(page.next_after_request_id.is_none());
        assert_eq!(
            service
                .inspect_build_obligation(tenant, Uuid::from_u128(4100))
                .await
                .unwrap()
                .state,
            ModuleBuildObligationState::InvalidEvidence
        );
    }

    async fn settle_fixture_build(service: &SeaOrmModuleBuildService, id: u32) {
        let mut request = request();
        request.request_id = Uuid::from_u128(u128::from(id));
        service.submit(request.clone()).await.unwrap();
        let claim = service
            .claim_queued(
                request.context.tenant_id.unwrap(),
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .unwrap();
        service
            .record_result(&claim.claim, cancelled_result(&request))
            .await
            .unwrap();
    }

    async fn inspect_fenced_settlement(
        service: &SeaOrmModuleBuildService,
        max_rows: u32,
    ) -> Result<(), ModuleBuildSettlementError> {
        let tx = crate::backend::begin_fenced_transaction(&service.db)
            .await
            .unwrap();
        let result = SeaOrmModuleBuildService::verify_global_settlement_in_tx(&tx, max_rows).await;
        tx.rollback().await.unwrap();
        result
    }

    #[tokio::test]
    async fn sqlite_fenced_settlement_scans_history_above_diagnostic_limit() {
        let service = build_service().await;
        for id in 1..=4100 {
            settle_fixture_build(&service, id).await;
        }
        assert!(
            service
                .inspect_global_obligations(MAX_BUILD_INVENTORY_ROWS)
                .await
                .is_err()
        );
        assert!(matches!(
            inspect_fenced_settlement(&service, 4096).await,
            Err(ModuleBuildSettlementError::BudgetExceeded { max_rows: 4096 })
        ));
        assert!(matches!(
            inspect_fenced_settlement(&service, 4099).await,
            Err(ModuleBuildSettlementError::BudgetExceeded { max_rows: 4099 })
        ));
        for budget in [0, MAX_BUILD_SETTLEMENT_ROWS + 1] {
            assert!(matches!(
                inspect_fenced_settlement(&service, budget).await,
                Err(ModuleBuildSettlementError::InvalidBudget)
            ));
        }
        // Exactly the total budget is valid, including a short final page.
        inspect_fenced_settlement(&service, 4100).await.unwrap();

        let mut unresolved = request();
        unresolved.request_id = Uuid::from_u128(4101);
        service.submit(unresolved.clone()).await.unwrap();
        assert!(matches!(
            inspect_fenced_settlement(&service, 4100).await,
            Err(ModuleBuildSettlementError::BudgetExceeded { max_rows: 4100 })
        ));
        assert!(matches!(
            inspect_fenced_settlement(&service, 4101).await,
            Err(ModuleBuildSettlementError::Unsettled {
                request_id,
                state: ModuleBuildObligationState::Queued,
                ..
            }) if request_id == unresolved.request_id
        ));

        // A corrupt completed row in the final page cannot be masked by
        // the many valid immutable terminal rows preceding it.
        permit_corrupt_fixture(&service).await;
        service
            .db
            .execute_unprepared(&format!(
                "UPDATE module_build_requests SET result='{{}}' WHERE request_id='{}'",
                Uuid::from_u128(4100)
            ))
            .await
            .unwrap();
        assert!(matches!(
            inspect_fenced_settlement(&service, 4101).await,
            Err(ModuleBuildSettlementError::Unsettled {
                request_id,
                state: ModuleBuildObligationState::InvalidEvidence,
                ..
            }) if request_id == Uuid::from_u128(4100)
        ));
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_fenced_settlement_retains_write_fence_across_pages() {
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
        let mut options = sea_orm::ConnectOptions::new(url.clone());
        options.max_connections(1).min_connections(1);
        let db = Database::connect(options).await.unwrap();
        let schema = format!("build_settlement_pages_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET search_path TO {schema}"
        ))
        .await
        .unwrap();
        let manager = SchemaManager::new(&db);
        crate::migrations::m20260716_000012_module_build_requests::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20260822_000044_module_build_execution_claims::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261224_000352_module_build_execution_fence::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261225_000353_module_build_settlement::Migration
            .up(&manager)
            .await
            .unwrap();
        let service = SeaOrmModuleBuildService::with_infrastructure(
            db.clone(),
            ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(NoopEventWriter)),
        );
        let count = BUILD_SETTLEMENT_PAGE_ROWS * 2;
        for id in 1..=count {
            settle_fixture_build(&service, id).await;
        }
        // Exactly two full pages, and no implicit budget expansion.
        assert!(matches!(
            inspect_fenced_settlement(&service, count - 1).await,
            Err(ModuleBuildSettlementError::BudgetExceeded { max_rows }) if max_rows == count - 1
        ));
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        SeaOrmModuleBuildService::verify_global_settlement_in_tx(&tx, count)
            .await
            .unwrap();
        let concurrent = Database::connect(url).await.unwrap();
        let writer = concurrent.begin().await.unwrap();
        assert!(
            writer
                .execute_unprepared(&format!(
                    "LOCK TABLE {schema}.module_build_requests IN ROW EXCLUSIVE MODE NOWAIT"
                ))
                .await
                .is_err()
        );
        writer.rollback().await.unwrap();
        tx.commit().await.unwrap();
        let writer = concurrent.begin().await.unwrap();
        writer
            .execute_unprepared(&format!(
                "LOCK TABLE {schema}.module_build_requests IN ROW EXCLUSIVE MODE NOWAIT"
            ))
            .await
            .unwrap();
        writer.rollback().await.unwrap();

        let mut unresolved = request();
        unresolved.request_id = Uuid::from_u128(u128::from(count + 1));
        service.submit(unresolved.clone()).await.unwrap();
        assert!(matches!(
            inspect_fenced_settlement(&service, count).await,
            Err(ModuleBuildSettlementError::BudgetExceeded { max_rows }) if max_rows == count
        ));
        assert!(matches!(
            inspect_fenced_settlement(&service, count + 1).await,
            Err(ModuleBuildSettlementError::Unsettled {
                request_id,
                state: ModuleBuildObligationState::Queued,
                ..
            }) if request_id == unresolved.request_id
        ));
        // A role able to acquire the relation lock but subject to RLS still
        // cannot certify a filtered view of the ledger.
        let role = format!("build_settlement_role_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!(
            "CREATE ROLE {role} NOLOGIN; GRANT USAGE ON SCHEMA {schema} TO {role};              GRANT SELECT, UPDATE, DELETE ON {schema}.module_build_requests TO {role}; SET ROLE {role}"
        )).await.unwrap();
        assert!(matches!(
            inspect_fenced_settlement(&service, count + 1).await,
            Err(ModuleBuildSettlementError::IncompleteVisibility)
        ));
        db.execute_unprepared("RESET ROLE; RESET search_path")
            .await
            .unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE; DROP ROLE {role}"))
            .await
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema/role privileges"]
    async fn postgres_build_obligation_diagnostics_refuse_rls_filtered_visibility() {
        let mut options = sea_orm::ConnectOptions::new(
            std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap(),
        );
        options.max_connections(1).min_connections(1);
        let db = Database::connect(options).await.unwrap();
        let schema = format!("build_inventory_{}", Uuid::new_v4().simple());
        let role = format!("build_inventory_role_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET search_path TO {schema}; CREATE ROLE {role} NOLOGIN"
        ))
        .await
        .unwrap();
        let manager = SchemaManager::new(&db);
        crate::migrations::m20260716_000012_module_build_requests::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20260822_000044_module_build_execution_claims::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261224_000352_module_build_execution_fence::Migration
            .up(&manager)
            .await
            .unwrap();
        crate::migrations::m20261225_000353_module_build_settlement::Migration
            .up(&manager)
            .await
            .unwrap();
        let service = SeaOrmModuleBuildService::with_infrastructure(
            db.clone(),
            ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(NoopEventWriter)),
        );
        let mut first_request = request();
        first_request.request_id = Uuid::from_u128(10);
        let mut second_request = request();
        second_request.request_id = Uuid::from_u128(20);
        service.submit(second_request.clone()).await.unwrap();
        service.submit(first_request.clone()).await.unwrap();
        let first = service
            .inspect_build_obligation_page(None, 1)
            .await
            .unwrap();
        assert_eq!(first.entries[0].request_id, first_request.request_id);
        assert_eq!(first.next_after_request_id, Some(first_request.request_id));
        let second = service
            .inspect_build_obligation_page(first.next_after_request_id, 1)
            .await
            .unwrap();
        assert_eq!(second.entries[0].request_id, second_request.request_id);
        assert!(second.next_after_request_id.is_none());
        let tenant = first_request.context.tenant_id.unwrap();
        assert_eq!(
            service
                .inspect_build_obligation(tenant, first_request.request_id)
                .await
                .unwrap()
                .state,
            ModuleBuildObligationState::Queued
        );

        db.execute_unprepared(&format!(
            "GRANT USAGE ON SCHEMA {schema} TO {role}; GRANT SELECT ON {schema}.module_build_requests TO {role}; SET ROLE {role}"
        )).await.unwrap();
        assert!(
            service
                .inspect_build_obligation_page(None, 1)
                .await
                .is_err()
        );
        assert!(
            service
                .inspect_build_obligation(tenant, first_request.request_id)
                .await
                .is_err()
        );
        db.execute_unprepared("RESET ROLE; RESET search_path")
            .await
            .unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE; DROP ROLE {role}"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn corrupted_request_cannot_be_replayed_or_claimed() {
        let service = build_service().await;
        let request = request();
        let tenant_id = request.context.tenant_id.expect("tenant");
        service.submit(request.clone()).await.expect("submit");
        let mut changed = request.clone();
        changed.limits.cpu_cores += 1;
        permit_corrupt_fixture(&service).await;
        service
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_build_requests SET request = ?1 WHERE request_id = ?2",
                [
                    sea_orm::Value::Json(Some(Box::new(
                        serde_json::to_value(changed).expect("json"),
                    ))),
                    SupportedBackend::Sqlite.uuid_value(request.request_id),
                ],
            ))
            .await
            .expect("corrupt request");
        assert!(matches!(
            service
                .claim_queued(
                    tenant_id,
                    request.request_id,
                    &request.project_id,
                    request.attempt
                )
                .await,
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));
        assert!(matches!(
            service.submit(request).await,
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));
    }

    #[tokio::test]
    async fn corrupt_terminal_result_cannot_be_replayed() {
        let service = build_service().await;
        let request = request();
        let tenant_id = request.context.tenant_id.expect("tenant");
        service.submit(request.clone()).await.expect("submit");
        let claimed = service
            .claim_queued(
                tenant_id,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .expect("claim");
        let result = cancelled_result(&request);
        service
            .record_result(&claimed.claim, result.clone())
            .await
            .expect("complete");
        permit_corrupt_fixture(&service).await;
        service
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_build_requests SET result = ?1 WHERE request_id = ?2",
                [
                    sea_orm::Value::Json(Some(Box::new(serde_json::json!({})))),
                    SupportedBackend::Sqlite.uuid_value(request.request_id),
                ],
            ))
            .await
            .expect("corrupt result");
        assert!(service.record_result(&claimed.claim, result).await.is_err());
        assert!(
            service
                .load_completed(tenant_id, request.request_id)
                .await
                .is_err()
        );
        assert!(matches!(
            service
                .claim_queued(
                    Uuid::new_v4(),
                    request.request_id,
                    &request.project_id,
                    request.attempt
                )
                .await,
            Err(ModuleBuildProtocolError::UnknownRequest)
        ));
    }

    #[tokio::test]
    async fn build_events_retain_the_submitted_command_context() {
        let event_writer = CapturingEventWriter::default();
        let service = build_service_with_event_writer(Arc::new(event_writer.clone())).await;
        let request = request();
        let context = request.context.clone();
        let tenant_id = context.tenant_id.expect("tenant");

        service.submit(request.clone()).await.expect("submit");
        let claimed = service
            .claim_queued(
                tenant_id,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .expect("claim queued request");
        service
            .record_result(&claimed.claim, cancelled_result(&claimed.request))
            .await
            .expect("record terminal result");

        let mut changed_context_retry = request.clone();
        changed_context_retry.context.trace_id = "trace-2".to_string();
        changed_context_retry.context.correlation_id = Uuid::new_v4();
        service
            .submit(changed_context_retry)
            .await
            .expect("changed observability context replays build submission");

        let events = event_writer
            .events
            .lock()
            .expect("capturing event writer lock")
            .clone();
        assert_eq!(events.len(), 2);
        for event in events {
            assert_eq!(event.tenant_id, tenant_id);
            assert_eq!(event.actor_id, Some(context.actor_id));
            assert_eq!(event.correlation_id, context.correlation_id);
            assert_eq!(event.trace_id.as_deref(), Some(context.trace_id.as_str()));
        }
    }

    #[tokio::test]
    async fn expired_claim_remains_fenced_and_only_exact_late_result_can_settle() {
        let service = build_service().await;
        let request = request();
        let tenant_id = request.context.tenant_id.expect("tenant");
        service.submit(request.clone()).await.expect("submit");
        let first = service
            .claim_queued(
                tenant_id,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .unwrap();
        service.db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_build_requests SET claimed_at = datetime('now', '-2 seconds'), lease_expires_at = datetime('now', '-1 second') WHERE request_id = ?1",
            [SupportedBackend::Sqlite.uuid_value(request.request_id)],
        )).await.unwrap();
        assert!(matches!(
            service
                .claim_queued(
                    tenant_id,
                    request.request_id,
                    &request.project_id,
                    request.attempt
                )
                .await,
            Err(ModuleBuildProtocolError::ReconciliationRequired)
        ));
        let (recovered, state) = service
            .recovery_claim(
                tenant_id,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .unwrap();
        assert_eq!(recovered.claim, first.claim);
        assert_eq!(state, ModuleBuildObligationState::ExpiredClaim);
        let mut wrong = first.claim.clone();
        wrong.claim_id = Uuid::new_v4();
        assert!(matches!(
            service
                .record_result(&wrong, cancelled_result(&request))
                .await,
            Err(ModuleBuildProtocolError::ExecutionClaimConflict)
        ));
        assert_eq!(
            service
                .record_result(&first.claim, cancelled_result(&request))
                .await
                .unwrap()
                .revision,
            3
        );
    }

    struct RecoveryOnlyWorker {
        execute_calls: std::sync::atomic::AtomicUsize,
        recover_calls: std::sync::atomic::AtomicUsize,
        result: Option<ModuleBuildResult>,
        fence: Mutex<Option<ModuleBuildExecutionFence>>,
    }

    #[async_trait::async_trait]
    impl ModuleBuildWorker for RecoveryOnlyWorker {
        async fn execute_build(
            &self,
            request: ModuleBuildRequest,
            fence: ModuleBuildExecutionFence,
        ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
            fence.validate_against(&request)?;
            *self.fence.lock().unwrap() = Some(fence);
            self.execute_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(ModuleBuildProtocolError::Transport(
                "lost worker response".into(),
            ))
        }

        async fn recover_completed(
            &self,
            request: ModuleBuildRequest,
            fence: ModuleBuildExecutionFence,
        ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
            fence.validate_against(&request)?;
            assert_eq!(self.fence.lock().unwrap().as_ref(), Some(&fence));
            self.recover_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.result
                .clone()
                .ok_or(ModuleBuildProtocolError::ReconciliationRequired)
        }
    }

    #[tokio::test]
    async fn lost_response_redelivery_queries_only_receipt_and_never_redispatches() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let service = build_service().await;
        let request = request();
        let tenant = request.context.tenant_id.unwrap();
        service.submit(request.clone()).await.unwrap();
        let mut worker = RecoveryOnlyWorker {
            execute_calls: AtomicUsize::new(0),
            recover_calls: AtomicUsize::new(0),
            result: None,
            fence: Mutex::new(None),
        };
        assert!(matches!(
            service
                .dispatch_queued(
                    tenant,
                    request.request_id,
                    "foreign",
                    request.attempt,
                    &worker
                )
                .await,
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));
        assert!(matches!(
            service
                .dispatch_queued(
                    tenant,
                    request.request_id,
                    &request.project_id,
                    request.attempt + 1,
                    &worker
                )
                .await,
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));
        assert_eq!(worker.execute_calls.load(Ordering::SeqCst), 0);
        assert!(matches!(
            service
                .dispatch_queued(
                    tenant,
                    request.request_id,
                    &request.project_id,
                    request.attempt,
                    &worker
                )
                .await,
            Err(ModuleBuildProtocolError::ReconciliationRequired)
        ));
        let (first, _) = service
            .recovery_claim(
                tenant,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .unwrap();
        assert!(matches!(
            service
                .dispatch_queued(
                    tenant,
                    request.request_id,
                    &request.project_id,
                    request.attempt,
                    &worker
                )
                .await,
            Err(ModuleBuildProtocolError::ExecutionInProgress)
        ));
        // Expired claim still blocks repeat execution; no worker receipt on
        // this replica is not evidence that the original job never ran.
        service.db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_build_requests SET claimed_at=datetime('now','-2 seconds'), lease_expires_at=datetime('now','-1 second') WHERE request_id=?1",
            [SupportedBackend::Sqlite.uuid_value(request.request_id)],
        )).await.unwrap();
        assert!(matches!(
            service
                .dispatch_queued(
                    tenant,
                    request.request_id,
                    &request.project_id,
                    request.attempt,
                    &worker
                )
                .await,
            Err(ModuleBuildProtocolError::ReconciliationRequired)
        ));
        let (current, _) = service
            .recovery_claim(
                tenant,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .unwrap();
        assert_eq!(current.claim, first.claim);
        worker.result = Some(cancelled_result(&request));
        let settled = service
            .dispatch_queued(
                tenant,
                request.request_id,
                &request.project_id,
                request.attempt,
                &worker,
            )
            .await
            .unwrap();
        assert_eq!(settled.revision, 3);
        assert_eq!(worker.execute_calls.load(Ordering::SeqCst), 1);
        assert_eq!(worker.recover_calls.load(Ordering::SeqCst), 3);
        assert!(matches!(
            service
                .dispatch_queued(
                    tenant,
                    request.request_id,
                    &request.project_id,
                    request.attempt,
                    &worker
                )
                .await,
            Err(ModuleBuildProtocolError::NotQueued)
        ));
    }

    #[tokio::test]
    async fn database_fence_rejects_old_dispatcher_reclaim_and_sqlite_replace() {
        let service = build_service().await;
        let request = request();
        let tenant = request.context.tenant_id.unwrap();
        service.submit(request.clone()).await.unwrap();
        let first = service
            .claim_queued(
                tenant,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .unwrap();
        // Even SQL emitted by the previous dispatcher cannot replace a claim.
        for sql in [
            "UPDATE module_build_requests SET execution_claim_id='foreign', revision=revision+1 WHERE request_id=?1",
            "UPDATE module_build_requests SET status='queued',execution_claim_id=NULL,claimed_at=NULL,lease_expires_at=NULL,revision=revision+1 WHERE request_id=?1",
            "DELETE FROM module_build_requests WHERE request_id=?1",
        ] {
            assert!(
                service
                    .db
                    .execute_raw(Statement::from_sql_and_values(
                        DbBackend::Sqlite,
                        sql,
                        [SupportedBackend::Sqlite.uuid_value(request.request_id)]
                    ))
                    .await
                    .is_err()
            );
        }
        let replaced = service.db.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT OR REPLACE INTO module_build_requests (request_id,tenant_id,project_id,idempotency_key,request_hash,request,attempt,revision,status,created_at)
             SELECT request_id,tenant_id,project_id,idempotency_key,request_hash,request,attempt,1,'queued',created_at FROM module_build_requests WHERE request_id=?1",
            [SupportedBackend::Sqlite.uuid_value(request.request_id)],
        )).await.unwrap();
        assert_eq!(replaced.rows_affected(), 0);
        let (current, _) = service
            .recovery_claim(
                tenant,
                request.request_id,
                &request.project_id,
                request.attempt,
            )
            .await
            .unwrap();
        assert_eq!(current.claim, first.claim);
    }

    #[test]
    fn request_rejects_unbounded_network_and_duplicate_profiles() {
        let mut request = request();
        request.network_policy = ModuleBuildNetworkPolicy::ScopedDependencyMaterialization {
            endpoints: Vec::new(),
        };
        assert!(matches!(
            request.validate(),
            Err(ModuleBuildProtocolError::InvalidNetworkPolicy)
        ));

        request.network_policy = ModuleBuildNetworkPolicy::Denied;
        request.validation_profiles = vec![
            ModuleBuildValidationProfile::Check,
            ModuleBuildValidationProfile::Check,
        ];
        assert!(matches!(
            request.validate(),
            Err(ModuleBuildProtocolError::InvalidValidationProfiles)
        ));

        request.validation_profiles = vec![
            ModuleBuildValidationProfile::Check,
            ModuleBuildValidationProfile::Test,
        ];
        request.authoring.sdk_version = "unversioned".to_string();
        assert!(matches!(
            request.validate(),
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));
    }

    #[test]
    fn request_rejects_unsafe_scenario_paths_and_missing_scenario_test_profile() {
        let mut request = request();
        request.scenario.source_path = "../tests/sandbox-scenario.json".to_string();
        assert!(matches!(
            request.validate(),
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));

        request.scenario.source_path = "tests/sandbox-scenario.json".to_string();
        request.validation_profiles = vec![ModuleBuildValidationProfile::Check];
        assert!(matches!(
            request.validate(),
            Err(ModuleBuildProtocolError::InvalidValidationProfiles)
        ));
    }

    #[test]
    fn request_preserves_only_monotonic_same_module_parent_lineage() {
        let mut request = request();
        request.expected_version = "1.1.0".to_string();
        request.parent_release = Some(ArtifactReleaseRef {
            slug: request.expected_module_slug.clone(),
            version: "1.0.0".to_string(),
            digest: digest('c'),
        });
        assert!(request.validate().is_ok());

        request.parent_release.as_mut().expect("parent").slug = "other_module".to_string();
        assert!(matches!(
            request.validate(),
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));
    }

    #[test]
    fn request_rejects_noncanonical_wit_world_and_component_target() {
        let mut request = request();
        request.wit.world = "rustok:module/another-world".to_string();
        assert!(matches!(
            request.validate(),
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));

        request.wit.world = MODULE_BUILD_WIT_WORLD.to_string();
        request.toolchain.component_target = "wasm32-unknown-unknown".to_string();
        assert!(matches!(
            request.validate(),
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));

        request.toolchain.component_target = MODULE_BUILD_COMPONENT_TARGET.to_string();
        request.runtime_abi = "rustok:module/runtime@2".to_string();
        assert!(matches!(
            request.validate(),
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));

        request.runtime_abi = MODULE_BUILD_RUNTIME_ABI.to_string();
        request.toolchain.rust_toolchain = "stable".to_string();
        assert!(matches!(
            request.validate(),
            Err(ModuleBuildProtocolError::InvalidRequest)
        ));
    }

    #[test]
    fn source_manifest_identity_is_bound_to_the_build_request() {
        let request = request();
        let bytes = serde_json::to_vec(&serde_json::json!({
            "schema_version": crate::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
            "slug": request.expected_module_slug.clone(),
            "version": request.expected_version.clone(),
            "payload_kind": "wasm_component",
            "module_kind": "optional",
            "runtime_abi": request.runtime_abi.clone(),
            "platform_compatibility": "^0.1",
            "entrypoint": "run"
        }))
        .expect("serialize source manifest");
        let manifest =
            crate::ModuleArtifactSourceManifest::parse(&bytes).expect("parse source manifest");
        assert!(
            manifest
                .validate_build_identity(
                    &request.expected_module_slug,
                    &request.expected_version,
                    &request.runtime_abi
                )
                .is_ok()
        );

        let mut mismatched = request;
        mismatched.expected_version = "2.0.0".to_string();
        assert!(
            manifest
                .validate_build_identity(
                    &mismatched.expected_module_slug,
                    &mismatched.expected_version,
                    &mismatched.runtime_abi
                )
                .is_err()
        );
    }

    #[test]
    fn successful_result_requires_admission_evidence() {
        let request = request();
        let result = ModuleBuildResult {
            protocol_version: MODULE_BUILD_PROTOCOL_VERSION,
            request_id: request.request_id,
            tenant_id: request.context.tenant_id.expect("tenant"),
            attempt: request.attempt,
            outcome: ModuleBuildOutcome::Succeeded,
            source_digest: request.source.digest.clone(),
            dependency_lock_digest: request.dependency_policy.lock_digest.clone(),
            toolchain_digest: request.toolchain.protocol_digest(),
            wit_digest: request.wit.protocol_digest(),
            component_digest: None,
            sbom_digest: None,
            provenance_digest: None,
            component_interface: None,
            evidence: ModuleBuildEvidence {
                log_reference: "cas://logs/1".to_string(),
                policy_report_reference: "cas://reports/1".to_string(),
                validation_results: Vec::new(),
                scenario_comparison: None,
                diagnostics: Vec::new(),
            },
            publication: None,
            metrics: ModuleBuildMetrics {
                duration_ms: 1,
                peak_memory_bytes: 1,
                output_bytes: 1,
            },
            retryable: false,
            next_action: ModuleBuildNextAction::AdmitArtifact,
        };
        assert!(matches!(
            result.validate_against(&request),
            Err(ModuleBuildProtocolError::InvalidResult)
        ));
    }

    #[test]
    fn publication_receipt_requires_a_signature_in_the_artifact_repository() {
        let reference = |marker| OciArtifactReference {
            registry: "registry.example".to_string(),
            repository: "modules/sample_module".to_string(),
            digest: digest(marker),
        };
        let mut receipt = ModuleBuildPublicationReceipt {
            artifact: reference('a'),
            signature_manifest: reference('d'),
            signature_authority: ModuleBuildSignatureAuthority::BuildService,
        };
        assert!(receipt.validate().is_ok());
        assert_eq!(
            receipt.signature_authority,
            ModuleBuildSignatureAuthority::BuildService
        );

        receipt.signature_manifest.repository = "modules/other_module".to_string();
        assert!(matches!(
            receipt.validate(),
            Err(ModuleBuildProtocolError::InvalidResult)
        ));
    }

    #[test]
    fn failed_result_requires_a_matching_structured_diagnostic() {
        let request = request();
        let mut result = ModuleBuildResult {
            protocol_version: MODULE_BUILD_PROTOCOL_VERSION,
            request_id: request.request_id,
            tenant_id: request.context.tenant_id.expect("tenant"),
            attempt: request.attempt,
            outcome: ModuleBuildOutcome::Failed(ModuleBuildFailureCode::ValidationFailed),
            source_digest: request.source.digest.clone(),
            dependency_lock_digest: request.dependency_policy.lock_digest.clone(),
            toolchain_digest: request.toolchain.protocol_digest(),
            wit_digest: request.wit.protocol_digest(),
            component_digest: None,
            sbom_digest: None,
            provenance_digest: None,
            component_interface: None,
            evidence: ModuleBuildEvidence {
                log_reference: "cas://logs/1".to_string(),
                policy_report_reference: "cas://reports/1".to_string(),
                validation_results: Vec::new(),
                scenario_comparison: None,
                diagnostics: Vec::new(),
            },
            publication: None,
            metrics: ModuleBuildMetrics {
                duration_ms: 1,
                peak_memory_bytes: 1,
                output_bytes: 1,
            },
            retryable: false,
            next_action: ModuleBuildNextAction::ReviseSource,
        };
        assert!(matches!(
            result.validate_against(&request),
            Err(ModuleBuildProtocolError::InvalidResult)
        ));

        result.evidence.diagnostics = vec![ModuleBuildDiagnostic {
            stage: ModuleBuildDiagnosticStage::Validation,
            code: ModuleBuildFailureCode::ValidationFailed,
        }];
        result.evidence.validation_results = vec![ModuleBuildValidationResult {
            profile: ModuleBuildValidationProfile::Check,
            outcome: ModuleBuildValidationOutcome::Failed,
        }];
        let validation = result.validate_against(&request);
        assert!(validation.is_ok(), "{validation:?}");

        result.evidence.diagnostics[0].stage = ModuleBuildDiagnosticStage::Build;
        assert!(matches!(
            result.validate_against(&request),
            Err(ModuleBuildProtocolError::InvalidResult)
        ));
    }

    #[test]
    fn result_rejects_a_toolchain_or_wit_digest_not_bound_to_the_request() {
        let request = request();
        let mut result = ModuleBuildResult {
            protocol_version: MODULE_BUILD_PROTOCOL_VERSION,
            request_id: request.request_id,
            tenant_id: request.context.tenant_id.expect("tenant"),
            attempt: request.attempt,
            outcome: ModuleBuildOutcome::Succeeded,
            source_digest: request.source.digest.clone(),
            dependency_lock_digest: request.dependency_policy.lock_digest.clone(),
            toolchain_digest: request.toolchain.protocol_digest(),
            wit_digest: request.wit.protocol_digest(),
            component_digest: Some(digest('c')),
            sbom_digest: Some(digest('d')),
            provenance_digest: Some(digest('e')),
            component_interface: Some(ModuleBuildComponentInterface {
                exports: vec!["run".to_string()],
                imports: Vec::new(),
            }),
            evidence: ModuleBuildEvidence {
                log_reference: "cas://logs/1".to_string(),
                policy_report_reference: "cas://reports/1".to_string(),
                validation_results: vec![
                    ModuleBuildValidationResult {
                        profile: ModuleBuildValidationProfile::Check,
                        outcome: ModuleBuildValidationOutcome::Passed,
                    },
                    ModuleBuildValidationResult {
                        profile: ModuleBuildValidationProfile::Test,
                        outcome: ModuleBuildValidationOutcome::Passed,
                    },
                ],
                scenario_comparison: Some(LocalSandboxScenarioComparison {
                    scenario_digest: request.scenario.digest.clone(),
                    result: LocalSandboxScenarioResult::Success,
                }),
                diagnostics: Vec::new(),
            },
            publication: None,
            metrics: ModuleBuildMetrics {
                duration_ms: 1,
                peak_memory_bytes: 1,
                output_bytes: 1,
            },
            retryable: false,
            next_action: ModuleBuildNextAction::AdmitArtifact,
        };
        let validation = result.validate_against(&request);
        assert!(validation.is_ok(), "{validation:?}");

        result
            .evidence
            .scenario_comparison
            .as_mut()
            .expect("scenario comparison")
            .scenario_digest = digest('f');
        assert!(matches!(
            result.validate_against(&request),
            Err(ModuleBuildProtocolError::InvalidResult)
        ));
        result
            .evidence
            .scenario_comparison
            .as_mut()
            .expect("scenario comparison")
            .scenario_digest = request.scenario.digest.clone();

        result.wit_digest = digest('f');
        assert!(matches!(
            result.validate_against(&request),
            Err(ModuleBuildProtocolError::InvalidResult)
        ));

        result.wit_digest = request.wit.protocol_digest();
        result.outcome = ModuleBuildOutcome::Failed(ModuleBuildFailureCode::WorkerUnavailable);
        result.evidence.validation_results.clear();
        result.evidence.scenario_comparison = None;
        result.evidence.diagnostics = vec![ModuleBuildDiagnostic {
            stage: ModuleBuildDiagnosticStage::Worker,
            code: ModuleBuildFailureCode::WorkerUnavailable,
        }];
        result.component_digest = None;
        result.sbom_digest = None;
        result.provenance_digest = None;
        result.component_interface = None;
        result.retryable = true;
        result.next_action = ModuleBuildNextAction::ReviseSource;
        assert!(matches!(
            result.validate_against(&request),
            Err(ModuleBuildProtocolError::InvalidResult)
        ));

        result.next_action = ModuleBuildNextAction::RetryBuild;
        assert!(result.validate_against(&request).is_ok());
    }
}
