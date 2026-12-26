use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use crate::{process::run_process, source::AttemptWorkspace};
use async_trait::async_trait;
use rustok_build_publication::{
    CommandRegistryCredentialBroker, CosignArtifactSigner, CosignSigningEnvironment,
    RegistryCredentialBroker, SignedOciArtifactPublicationError, publish_signed_oci_artifact,
    validate_fixed_program,
};
use rustok_modules::{
    ArtifactAdmissionLimits, ModuleBuildDiagnostic, ModuleBuildEvidence, ModuleBuildExecutionFence,
    ModuleBuildFailureCode, ModuleBuildMetrics, ModuleBuildNextAction, ModuleBuildOutcome,
    ModuleBuildProtocolError, ModuleBuildPublicationReceipt, ModuleBuildRequest, ModuleBuildResult,
    ModuleBuildScenario, ModuleBuildSignatureAuthority, ModuleBuildWorker,
    ModuleBuildWorkerReadiness, OciArtifactPublicationTarget,
};
use rustok_sandbox::LocalSandboxScenario;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::{Instant, timeout_at};

use crate::{
    ArtifactDescriptorError, ArtifactDescriptorFinalizer, BuildEvidenceError,
    BuildEvidenceInspector, CargoMetadataError, CargoMetadataInspector, ComponentArtifactError,
    ComponentArtifactInspector, DependencyMaterializationError, OciScopedDependencyMaterializer,
    PublicationBundleCollector, PublicationBundleError, SourceMaterializationError,
    SourceMaterializer, SourcePolicyError, SourcePolicyPreflight, WitContractError,
    WitContractInspector,
};

const MAX_PUBLICATION_WINDOW: Duration = Duration::from_secs(14 * 60);
const CREDENTIAL_LEASE_SAFETY_MARGIN: Duration = Duration::from_secs(30);
const MAX_ISOLATION_ATTESTATION_BYTES: u64 = 16 * 1024;
const MAX_OCI_JOB_PID_LIMIT: u32 = 1_024;
const MAX_OCI_JOB_FILE_LIMIT: u32 = 65_536;
const MAX_OCI_JOB_RECEIPT_BYTES: u64 = 8 * 1024;
const MAX_SCENARIO_BYTES: u64 = 512 * 1024;
const MAX_TERMINAL_RECEIPT_BYTES: u64 = 2 * 1024 * 1024;
const TERMINAL_RECEIPT_FILE: &str = "terminal-result.json";
const LOCAL_TERMINAL_RECEIPT_VERSION: u32 = 1;
/// External receipt contract emitted by the independently deployed OCI-job
/// launcher. A new version is required whenever a launcher claim becomes part
/// of the worker's acceptance decision.
const OCI_JOB_RECEIPT_PROTOCOL_VERSION: u32 = 8;

/// Deployment-owned OCI job runtime required for untrusted build execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OciJobRuntime {
    Gvisor,
    Kata,
}

impl OciJobRuntime {
    fn from_env() -> Result<Self, String> {
        match std::env::var("RUSTOK_MODULE_BUILD_JOB_RUNTIME")
            .map_err(|_| "RUSTOK_MODULE_BUILD_JOB_RUNTIME must be configured".to_string())?
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "gvisor" => Ok(Self::Gvisor),
            "kata" => Ok(Self::Kata),
            _ => Err("RUSTOK_MODULE_BUILD_JOB_RUNTIME must be one of: gvisor, kata".to_string()),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Gvisor => "gvisor",
            Self::Kata => "kata",
        }
    }
}

/// Fixed deployment-owned OCI-job launcher. It receives one immutable request
/// on standard input, launches the build in the configured hardened runtime,
/// and returns exactly one JSON `ModuleBuildResult` on standard output. It is
/// never selected by request data.
pub struct OciJobBuildWorker {
    job_launcher_path: PathBuf,
    job_launcher_digest: String,
    job_runtime: OciJobRuntime,
    job_image_digest: String,
    cargo_metadata: CargoMetadataInspector,
    source_materializer: SourceMaterializer,
    dependency_materializer: Option<OciScopedDependencyMaterializer>,
    wit_contract: WitContractInspector,
    publication_target: OciArtifactPublicationTarget,
    registry_credentials: Arc<dyn RegistryCredentialBroker>,
    signer: CosignArtifactSigner,
    request_timeout: Duration,
    isolation_attestation_path: PathBuf,
}

impl std::fmt::Debug for OciJobBuildWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OciJobBuildWorker")
            .field("job_launcher_path", &self.job_launcher_path)
            .field("job_launcher_digest", &self.job_launcher_digest)
            .field("job_runtime", &self.job_runtime)
            .field("job_image_digest", &self.job_image_digest)
            .field("publication_target", &self.publication_target)
            .field("request_timeout", &self.request_timeout)
            .field(
                "isolation_attestation_path",
                &self.isolation_attestation_path,
            )
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct OciJobIsolationAttestation {
    protocol_version: u32,
    runtime: String,
    image_digest: String,
    launcher_digest: String,
    privileged: bool,
    host_mounts: bool,
    container_socket: bool,
    host_pid: bool,
    host_network: bool,
    tenant_database_access: bool,
    general_platform_secret_access: bool,
    network_mode: String,
    resource_limits: bool,
    pid_limit: u32,
    file_limit: u32,
    ephemeral_job: bool,
    read_only_cargo_seed: bool,
    private_writable_cargo_home: bool,
    private_supervisor_receipt: bool,
}

/// Terminal evidence written by the deployment-owned OCI launcher into the
/// request-scoped supervisor-only directory, never guest output. This is a
/// closed schema:
/// the worker must not accept launcher-controlled extensions that could be
/// mistaken for an attested isolation fact by a future caller.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct OciJobReceipt {
    protocol_version: u32,
    request_id: String,
    source_digest: String,
    scenario_digest: String,
    attempt: u32,
    dependency_lock_digest: String,
    toolchain_digest: String,
    wit_digest: String,
    component_target: String,
    cargo_digest: String,
    rustc_digest: String,
    request_digest: String,
    execution_fence_digest: String,
    cargo_cache_digest: String,
    result_digest: String,
    runtime: String,
    image_digest: String,
    job_id: String,
}

struct OciBuildInputDigests<'a> {
    request: &'a str,
    cargo: &'a str,
    rustc: &'a str,
    execution_fence: &'a str,
    cargo_cache: &'a str,
    result: &'a str,
}

impl OciJobReceipt {
    fn matches_request(
        &self,
        request: &ModuleBuildRequest,
        runtime: OciJobRuntime,
        image_digest: &str,
        inputs: &OciBuildInputDigests<'_>,
    ) -> bool {
        self.protocol_version == OCI_JOB_RECEIPT_PROTOCOL_VERSION
            && self.request_id == request.request_id.to_string()
            && self.source_digest == request.source.digest.as_str()
            && self.scenario_digest == request.scenario.digest
            && self.attempt == request.attempt
            && self.dependency_lock_digest == request.dependency_policy.lock_digest.as_str()
            && self.toolchain_digest == request.toolchain.protocol_digest()
            && self.wit_digest == request.wit.protocol_digest()
            && self.component_target == request.toolchain.component_target
            && self.cargo_digest == inputs.cargo
            && self.rustc_digest == inputs.rustc
            && self.request_digest == inputs.request
            && self.execution_fence_digest == inputs.execution_fence
            && self.cargo_cache_digest == inputs.cargo_cache
            && self.result_digest == inputs.result
            && self.runtime == runtime.as_str()
            && self.image_digest == image_digest
            && is_valid_oci_job_id(&self.job_id)
    }
}

impl OciJobBuildWorker {
    pub fn from_env(request_timeout: Duration) -> Result<Self, String> {
        let job_launcher_path = PathBuf::from(
            std::env::var("RUSTOK_MODULE_BUILD_JOB_LAUNCHER")
                .map_err(|_| "RUSTOK_MODULE_BUILD_JOB_LAUNCHER must be configured".to_string())?,
        );
        let job_launcher_digest = std::env::var("RUSTOK_MODULE_BUILD_JOB_LAUNCHER_DIGEST")
            .map_err(|_| {
                "RUSTOK_MODULE_BUILD_JOB_LAUNCHER_DIGEST must be configured".to_string()
            })?;
        let job_runtime = OciJobRuntime::from_env()?;
        let job_image_digest = std::env::var("RUSTOK_MODULE_BUILD_JOB_IMAGE_DIGEST")
            .map_err(|_| "RUSTOK_MODULE_BUILD_JOB_IMAGE_DIGEST must be configured".to_string())?;
        if !is_sha256_digest(&job_image_digest) {
            return Err("RUSTOK_MODULE_BUILD_JOB_IMAGE_DIGEST must be a sha256 digest".to_string());
        }
        let workdir = PathBuf::from(
            std::env::var("RUSTOK_MODULE_BUILD_WORKDIR")
                .map_err(|_| "RUSTOK_MODULE_BUILD_WORKDIR must be configured".to_string())?,
        );
        let source_root = PathBuf::from(
            std::env::var("RUSTOK_MODULE_BUILD_SOURCE_ROOT")
                .map_err(|_| "RUSTOK_MODULE_BUILD_SOURCE_ROOT must be configured".to_string())?,
        );
        let cargo_path = PathBuf::from(
            std::env::var("RUSTOK_MODULE_BUILD_CARGO")
                .map_err(|_| "RUSTOK_MODULE_BUILD_CARGO must be configured".to_string())?,
        );
        let cargo_digest = std::env::var("RUSTOK_MODULE_BUILD_CARGO_DIGEST")
            .map_err(|_| "RUSTOK_MODULE_BUILD_CARGO_DIGEST must be configured".to_string())?;
        let rustc_path = PathBuf::from(
            std::env::var("RUSTOK_MODULE_BUILD_RUSTC")
                .map_err(|_| "RUSTOK_MODULE_BUILD_RUSTC must be configured".to_string())?,
        );
        let rustc_digest = std::env::var("RUSTOK_MODULE_BUILD_RUSTC_DIGEST")
            .map_err(|_| "RUSTOK_MODULE_BUILD_RUSTC_DIGEST must be configured".to_string())?;
        let cargo_home = PathBuf::from(
            std::env::var("RUSTOK_MODULE_BUILD_CARGO_HOME")
                .map_err(|_| "RUSTOK_MODULE_BUILD_CARGO_HOME must be configured".to_string())?,
        );
        let wasm_tools_path = PathBuf::from(
            std::env::var("RUSTOK_MODULE_BUILD_WASM_TOOLS")
                .map_err(|_| "RUSTOK_MODULE_BUILD_WASM_TOOLS must be configured".to_string())?,
        );
        let wasm_tools_digest = std::env::var("RUSTOK_MODULE_BUILD_WASM_TOOLS_DIGEST")
            .map_err(|_| "RUSTOK_MODULE_BUILD_WASM_TOOLS_DIGEST must be configured".to_string())?;
        let dependency_materializer = match (
            std::env::var("RUSTOK_MODULE_BUILD_DEPENDENCY_MATERIALIZER"),
            std::env::var("RUSTOK_MODULE_BUILD_DEPENDENCY_MATERIALIZER_DIGEST"),
        ) {
            (Ok(path), Ok(digest)) => Some(OciScopedDependencyMaterializer::new(
                PathBuf::from(path),
                digest,
            )?),
            (Err(std::env::VarError::NotPresent), Err(std::env::VarError::NotPresent)) => None,
            _ => {
                return Err(
                    "dependency materializer path and digest must be configured together".into(),
                );
            }
        };
        let publication_target = OciArtifactPublicationTarget {
            registry: std::env::var("RUSTOK_MODULE_BUILD_PUBLICATION_REGISTRY").map_err(|_| {
                "RUSTOK_MODULE_BUILD_PUBLICATION_REGISTRY must be configured".to_string()
            })?,
            repository: std::env::var("RUSTOK_MODULE_BUILD_PUBLICATION_REPOSITORY").map_err(
                |_| "RUSTOK_MODULE_BUILD_PUBLICATION_REPOSITORY must be configured".to_string(),
            )?,
        };
        publication_target
            .validate()
            .map_err(|error| error.to_string())?;
        let credential_broker_path = PathBuf::from(
            std::env::var("RUSTOK_MODULE_BUILD_REGISTRY_CREDENTIAL_BROKER").map_err(|_| {
                "RUSTOK_MODULE_BUILD_REGISTRY_CREDENTIAL_BROKER must be configured".to_string()
            })?,
        );
        let credential_broker_digest = std::env::var(
            "RUSTOK_MODULE_BUILD_REGISTRY_CREDENTIAL_BROKER_DIGEST",
        )
        .map_err(|_| {
            "RUSTOK_MODULE_BUILD_REGISTRY_CREDENTIAL_BROKER_DIGEST must be configured".to_string()
        })?;
        let registry_credentials = Arc::new(CommandRegistryCredentialBroker::new(
            credential_broker_path,
            credential_broker_digest,
        )?);
        let cosign_path = PathBuf::from(
            std::env::var("RUSTOK_MODULE_BUILD_COSIGN_PROGRAM")
                .map_err(|_| "RUSTOK_MODULE_BUILD_COSIGN_PROGRAM must be configured".to_string())?,
        );
        let cosign_digest =
            std::env::var("RUSTOK_MODULE_BUILD_COSIGN_PROGRAM_DIGEST").map_err(|_| {
                "RUSTOK_MODULE_BUILD_COSIGN_PROGRAM_DIGEST must be configured".to_string()
            })?;
        let cosign_key_reference = std::env::var("RUSTOK_MODULE_BUILD_COSIGN_KEY_REFERENCE")
            .map_err(|_| {
                "RUSTOK_MODULE_BUILD_COSIGN_KEY_REFERENCE must be configured".to_string()
            })?;
        let signing_mode = std::env::var("RUSTOK_MODULE_BUILD_COSIGN_SIGNING_MODE")
            .map_err(|_| "RUSTOK_MODULE_BUILD_COSIGN_SIGNING_MODE must be configured".to_string())?
            .parse()?;
        let environment_path =
            std::env::var_os("RUSTOK_MODULE_BUILD_COSIGN_SIGNING_ENV_FILE").map(PathBuf::from);
        let signer = CosignArtifactSigner::new(
            cosign_path,
            cosign_digest,
            cosign_key_reference,
            publication_target.clone(),
            signing_mode,
            CosignSigningEnvironment::from_mount(environment_path.as_deref())?,
        )?;
        let isolation_attestation_path = PathBuf::from(
            std::env::var("RUSTOK_MODULE_BUILD_ISOLATION_ATTESTATION").map_err(|_| {
                "RUSTOK_MODULE_BUILD_ISOLATION_ATTESTATION must be configured".to_string()
            })?,
        );
        load_isolation_attestation(
            &isolation_attestation_path,
            job_runtime,
            &job_image_digest,
            &job_launcher_digest,
        )?;
        Self::new(
            job_launcher_path,
            job_launcher_digest,
            job_runtime,
            job_image_digest,
            workdir,
            source_root,
            CargoMetadataInspector::new(
                cargo_path,
                cargo_digest,
                rustc_path,
                rustc_digest,
                cargo_home,
            )?,
            dependency_materializer,
            wasm_tools_path,
            wasm_tools_digest,
            publication_target,
            registry_credentials,
            signer,
            request_timeout,
            isolation_attestation_path,
        )
    }

    fn new(
        job_launcher_path: PathBuf,
        job_launcher_digest: String,
        job_runtime: OciJobRuntime,
        job_image_digest: String,
        workdir: PathBuf,
        source_root: PathBuf,
        cargo_metadata: CargoMetadataInspector,
        dependency_materializer: Option<OciScopedDependencyMaterializer>,
        wasm_tools_path: PathBuf,
        wasm_tools_digest: String,
        publication_target: OciArtifactPublicationTarget,
        registry_credentials: Arc<dyn RegistryCredentialBroker>,
        signer: CosignArtifactSigner,
        request_timeout: Duration,
        isolation_attestation_path: PathBuf,
    ) -> Result<Self, String> {
        if !cfg!(target_os = "linux") {
            return Err("module build worker requires Linux process-group ownership".into());
        }
        if !workdir.is_absolute()
            || !isolation_attestation_path.is_absolute()
            || !is_sha256_digest(&job_image_digest)
        {
            return Err(
                "module build workdir must be absolute and the job image must be digest-pinned"
                    .to_string(),
            );
        }
        validate_fixed_program(
            &job_launcher_path,
            &job_launcher_digest,
            "module build OCI job launcher",
        )?;
        publication_target
            .validate()
            .map_err(|error| format!("module build publication target is invalid: {error}"))?;
        if !signer.authorizes_target(&publication_target) {
            return Err("module build signing target does not match publication target".into());
        }
        let workdir_metadata = std::fs::metadata(&workdir).map_err(|error| {
            format!(
                "module build workdir {} cannot be inspected: {error}",
                workdir.display()
            )
        })?;
        if !workdir_metadata.is_dir() || request_timeout.is_zero() {
            return Err("module build job launcher configuration is invalid".to_string());
        }
        let source_materializer = SourceMaterializer::new(source_root, workdir)?;
        source_materializer.validate_cache_root(cargo_metadata.default_cargo_home())?;
        Ok(Self {
            job_launcher_path,
            job_launcher_digest,
            job_runtime,
            job_image_digest,
            cargo_metadata,
            source_materializer,
            dependency_materializer,
            wit_contract: WitContractInspector::new(wasm_tools_path, wasm_tools_digest)?,
            publication_target,
            registry_credentials,
            signer,
            request_timeout,
            isolation_attestation_path,
        })
    }
}

#[async_trait]
impl ModuleBuildWorker for OciJobBuildWorker {
    async fn execute_build(
        &self,
        request: ModuleBuildRequest,
        fence: ModuleBuildExecutionFence,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
        request.validate()?;
        fence.validate_against(&request)?;
        let execution_timeout = self
            .request_timeout
            .min(Duration::from_millis(request.limits.wall_clock_ms));
        let execution_deadline = Instant::now()
            .checked_add(execution_timeout)
            .ok_or(ModuleBuildProtocolError::InvalidLimits)?;
        let result = timeout_at(
            execution_deadline,
            self.execute_build_until(request, fence, execution_deadline),
        )
        .await
        .map_err(|_| {
            ModuleBuildProtocolError::Transport(
                "module build deadline elapsed; settlement unconfirmed".into(),
            )
        })?;
        if Instant::now() >= execution_deadline {
            return Err(ModuleBuildProtocolError::Transport(
                "module build result arrived after deadline".into(),
            ));
        }
        result
    }

    async fn recover_completed(
        &self,
        request: ModuleBuildRequest,
        fence: ModuleBuildExecutionFence,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
        request.validate()?;
        fence.validate_against(&request)?;
        // This path cannot reserve a directory, materialize source, invoke
        // a tool or publish. A local miss never proves remote absence.
        let deadline = Instant::now()
            .checked_add(self.request_timeout)
            .ok_or(ModuleBuildProtocolError::InvalidLimits)?;
        let result = timeout_at(deadline, async {
            if !self.is_ready() {
                return Err(ModuleBuildProtocolError::ReconciliationRequired);
            }
            let workspace = self
                .source_materializer
                .find_existing(&request)
                .await
                .map_err(|_| ModuleBuildProtocolError::ReconciliationRequired)?
                .ok_or(ModuleBuildProtocolError::ReconciliationRequired)?;
            let request_json = serde_json::to_vec(&request)
                .map_err(|_| ModuleBuildProtocolError::InvalidRequest)?;
            let digest = oci_job_request_digest(&request_json);
            let local_scope = self.local_receipt_scope(&fence)?;
            tokio::task::spawn_blocking(move || {
                load_terminal_receipt(&workspace, &request, &digest, &local_scope, deadline)
            })
            .await
            .map_err(|_| ModuleBuildProtocolError::ReconciliationRequired)?
            .map_err(|_| ModuleBuildProtocolError::ReconciliationRequired)
        })
        .await
        .map_err(|_| ModuleBuildProtocolError::ReconciliationRequired)?;
        if Instant::now() >= deadline {
            return Err(ModuleBuildProtocolError::ReconciliationRequired);
        }
        result
    }
}

impl OciJobBuildWorker {
    async fn execute_build_until(
        &self,
        request: ModuleBuildRequest,
        fence: ModuleBuildExecutionFence,
        execution_deadline: Instant,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
        if !self.is_ready() {
            return Err(ModuleBuildProtocolError::Transport(
                "module build worker isolation boundary is not ready".to_string(),
            ));
        }
        let request_json = serde_json::to_vec(&request)
            .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        let request_digest = oci_job_request_digest(&request_json);
        let local_scope = self.local_receipt_scope(&fence)?;
        let mut workspace = self
            .source_materializer
            .reserve(&request)
            .await
            .map_err(ModuleBuildProtocolError::Transport)?;
        if !workspace.is_new {
            return tokio::task::spawn_blocking(move || {
                load_terminal_receipt(
                    &workspace,
                    &request,
                    &request_digest,
                    &local_scope,
                    execution_deadline,
                )
            })
            .await
            .map_err(|_| {
                ModuleBuildProtocolError::Transport(
                    "local terminal receipt read unconfirmed".into(),
                )
            })?;
        }
        let result = match self
            .execute_build_job(
                &request,
                &request_json,
                &request_digest,
                &fence.protocol_digest(),
                &mut workspace,
                execution_deadline,
            )
            .await
        {
            Ok(result) => result,
            Err(error) => {
                // A returned preflight error with no external invocation is
                // safe to retry. Cancellation does not enter this branch.
                if !workspace.external_started {
                    tokio::task::spawn_blocking(move || workspace.cleanup_unstarted(false))
                        .await
                        .map_err(|_| {
                            ModuleBuildProtocolError::Transport(
                                "unstarted build cleanup unconfirmed".into(),
                            )
                        })?
                        .map_err(ModuleBuildProtocolError::Transport)?;
                }
                return Err(error);
            }
        };
        validate_terminal_result(&result, &request)?;
        if Instant::now() >= execution_deadline {
            return Err(ModuleBuildProtocolError::Transport(
                "module build deadline elapsed before terminal receipt".into(),
            ));
        }
        tokio::task::spawn_blocking(move || {
            persist_terminal_receipt(
                &workspace,
                &result,
                &request_digest,
                &local_scope,
                execution_deadline,
            )?;
            if !workspace.external_started
                && let Err(error) = workspace.cleanup_unstarted(true)
            {
                tracing::warn!(%error, "terminal preflight workspace cleanup failed");
            }
            workspace.verify_root().map_err(|_| {
                ModuleBuildProtocolError::Transport("local terminal receipt root changed".into())
            })?;
            Ok(result)
        })
        .await
        .map_err(|_| {
            ModuleBuildProtocolError::Transport("local terminal receipt write unconfirmed".into())
        })?
    }

    fn local_receipt_scope(
        &self,
        fence: &ModuleBuildExecutionFence,
    ) -> Result<String, ModuleBuildProtocolError> {
        let bytes = serde_json::to_vec(&(
            fence,
            self.job_runtime.as_str(),
            &self.job_image_digest,
            &self.job_launcher_digest,
            self.cargo_metadata.cargo_digest(),
            self.cargo_metadata.rustc_digest(),
            self.wit_contract.digest(),
            self.dependency_materializer
                .as_ref()
                .map(OciScopedDependencyMaterializer::digest),
            &self.publication_target,
            self.signer
                .authority_digest()
                .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?,
        ))
        .map_err(|_| {
            ModuleBuildProtocolError::Transport("local receipt scope encoding failed".into())
        })?;
        let mut hasher = Sha256::new();
        hasher.update(b"rustok.module.build.local-receipt-scope.v8\0");
        hasher.update(bytes);
        Ok(format!("sha256:{}", hex::encode(hasher.finalize())))
    }

    async fn execute_build_job(
        &self,
        request: &ModuleBuildRequest,
        request_json: &[u8],
        request_digest: &str,
        execution_fence_digest: &str,
        workspace: &mut AttemptWorkspace,
        execution_deadline: Instant,
    ) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
        let scoped_materialization = matches!(
            request.network_policy,
            rustok_modules::ModuleBuildNetworkPolicy::ScopedDependencyMaterialization { .. }
        );
        let prepared = if scoped_materialization {
            self.source_materializer
                .materialize_dependency_source(request, workspace, execution_deadline)
                .await
        } else {
            self.source_materializer
                .materialize(request, workspace, execution_deadline)
                .await
        };
        let mut source = match prepared {
            Ok(source) => source,
            Err(SourceMaterializationError::DigestMismatch) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::SourceDigestMismatch,
                ));
            }
            Err(SourceMaterializationError::UnsafeArchive) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::UnsafeArchive,
                ));
            }
            Err(SourceMaterializationError::ResourceLimit) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::ResourceLimitExceeded,
                ));
            }
            Err(SourceMaterializationError::Internal(error)) => {
                return Err(ModuleBuildProtocolError::Transport(error));
            }
        };
        // The scoped preparation requires two independent source copies.
        // Charge both against the same local input budget before running a tool.
        let copies = if scoped_materialization { 2 } else { 1 };
        let Some(cache_budget) = source
            .extracted_bytes()
            .checked_mul(copies)
            .and_then(|bytes| request.limits.disk_bytes.checked_sub(bytes))
        else {
            return Ok(failed_result(
                request,
                ModuleBuildFailureCode::ResourceLimitExceeded,
            ));
        };
        let descriptor_result =
            ArtifactDescriptorFinalizer::load(source.source_dir(), request).await;
        source
            .verify_tree(execution_deadline)
            .await
            .map_err(ModuleBuildProtocolError::Transport)?;
        let artifact_descriptor = match descriptor_result {
            Ok(descriptor) => descriptor,
            Err(ArtifactDescriptorError::Invalid) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::SourceManifestInvalid,
                ));
            }
            Err(ArtifactDescriptorError::ResourceLimit) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::ResourceLimitExceeded,
                ));
            }
            Err(ArtifactDescriptorError::Internal(error)) => {
                return Err(ModuleBuildProtocolError::Transport(error));
            }
        };
        let scenario_result = validate_source_scenario(
            source.source_dir(),
            &request.scenario,
            artifact_descriptor.capabilities(),
        )
        .await;
        source
            .verify_tree(execution_deadline)
            .await
            .map_err(ModuleBuildProtocolError::Transport)?;
        match scenario_result {
            Ok(()) => {}
            Err(ScenarioContractError::Invalid) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::ScenarioContractInvalid,
                ));
            }
            Err(ScenarioContractError::ResourceLimit) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::ResourceLimitExceeded,
                ));
            }
            Err(ScenarioContractError::Internal(error)) => {
                return Err(ModuleBuildProtocolError::Transport(error));
            }
        }
        let source_policy = SourcePolicyPreflight::inspect(source.source_dir(), request).await;
        source
            .verify_tree(execution_deadline)
            .await
            .map_err(ModuleBuildProtocolError::Transport)?;
        match source_policy {
            Ok(()) => {}
            Err(SourcePolicyError::DependencyPolicyDenied) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::DependencyPolicyDenied,
                ));
            }
            Err(SourcePolicyError::BuildScriptDenied) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::BuildScriptDenied,
                ));
            }
            Err(SourcePolicyError::NativeLinkDenied) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::NativeLinkDenied,
                ));
            }
            Err(SourcePolicyError::Internal(error)) => {
                return Err(ModuleBuildProtocolError::Transport(error));
            }
        }
        let producer_home = match &request.network_policy {
            rustok_modules::ModuleBuildNetworkPolicy::Denied => {
                self.cargo_metadata.default_cargo_home().to_path_buf()
            }
            rustok_modules::ModuleBuildNetworkPolicy::ScopedDependencyMaterialization {
                ..
            } => {
                let Some(materializer) = &self.dependency_materializer else {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::NetworkPolicyDenied,
                    ));
                };
                workspace.external_started = true;
                let materialization = materializer
                    .materialize(
                        source.source_dir(),
                        source.job_dir(),
                        request,
                        execution_fence_digest,
                        cache_budget,
                        execution_deadline,
                    )
                    .await;
                source
                    .verify_tree(execution_deadline)
                    .await
                    .map_err(ModuleBuildProtocolError::Transport)?;
                match materialization {
                    Ok(cargo_home) => cargo_home,
                    Err(DependencyMaterializationError::EndpointDenied) => {
                        return Ok(failed_result(
                            request,
                            ModuleBuildFailureCode::NetworkPolicyDenied,
                        ));
                    }
                    Err(DependencyMaterializationError::ResourceLimit) => {
                        return Ok(failed_result(
                            request,
                            ModuleBuildFailureCode::ResourceLimitExceeded,
                        ));
                    }
                    Err(DependencyMaterializationError::Internal(error)) => {
                        return Err(ModuleBuildProtocolError::Transport(error));
                    }
                }
            }
        };
        if scoped_materialization {
            // Do not build from the source visible to the network-scoped job.
            // The build source is freshly extracted from the verified CAS under
            // its separate, create-only job directory after that tool returns.
            source = self
                .source_materializer
                .materialize(request, workspace, execution_deadline)
                .await
                .map_err(|_| {
                    ModuleBuildProtocolError::Transport(
                        "verified build source cannot be materialized after dependency preparation"
                            .into(),
                    )
                })?;
            SourcePolicyPreflight::inspect(source.source_dir(), request)
                .await
                .map_err(|_| {
                    ModuleBuildProtocolError::Transport(
                        "build source policy changed after dependency preparation".into(),
                    )
                })?;
        }
        let locked =
            crate::policy::read_verified_lock(source.source_dir(), request).map_err(|_| {
                ModuleBuildProtocolError::Transport(
                    "verified Cargo.lock unavailable for cache import".into(),
                )
            })?;
        // Keep trusted metadata scratch, the seed and supervisor evidence
        // outside even the final job root, not merely distinct within it.
        let metadata_dir = workspace.root.join("metadata");
        tokio::fs::create_dir(&metadata_dir)
            .await
            .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        let metadata_home = metadata_dir.join("cargo-home");
        let seed_dir = workspace.root.join("cargo-cache-seed");
        let build_home = source.job_dir().join("build-cargo-home");
        let metadata_user_home = metadata_dir.join("home");
        let metadata_target_dir = metadata_dir.join("target");
        let lock_digest = request.dependency_policy.lock_digest.clone();
        let dependency_policy = request.dependency_policy.clone();
        let staged = {
            let metadata_home = metadata_home.clone();
            tokio::task::spawn_blocking(move || {
                let producer_bytes = if scoped_materialization {
                    crate::materializer::validate_materialized_cache(&producer_home, cache_budget)
                        .map_err(|error| match error {
                        DependencyMaterializationError::ResourceLimit => {
                            crate::offline_cache::CacheError::ResourceLimit
                        }
                        _ => crate::offline_cache::CacheError::Unverified,
                    })?
                } else {
                    0
                };
                let budget = cache_budget
                    .checked_sub(producer_bytes)
                    .ok_or(crate::offline_cache::CacheError::ResourceLimit)?;
                let snapshot = crate::offline_cache::stage_metadata_home(
                    &producer_home,
                    &metadata_home,
                    &lock_digest,
                    &locked,
                    &dependency_policy,
                    budget,
                    execution_deadline,
                )?;
                Ok::<_, crate::offline_cache::CacheError>((snapshot, budget))
            })
            .await
            .map_err(|_| {
                ModuleBuildProtocolError::Transport("offline cache preparation unconfirmed".into())
            })?
        };
        if staged.is_err() {
            source
                .verify_tree(execution_deadline)
                .await
                .map_err(ModuleBuildProtocolError::Transport)?;
        }
        let (cache_snapshot, remaining_cache_budget) = match staged {
            Ok(staged) => staged,
            Err(crate::offline_cache::CacheError::ResourceLimit) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::ResourceLimitExceeded,
                ));
            }
            Err(crate::offline_cache::CacheError::Unverified) => {
                return Err(ModuleBuildProtocolError::Transport(
                    "offline cache does not prove the locked dependencies".into(),
                ));
            }
            Err(crate::offline_cache::CacheError::DependencyPolicyDenied) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::DependencyPolicyDenied,
                ));
            }
            Err(crate::offline_cache::CacheError::BuildScriptDenied) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::BuildScriptDenied,
                ));
            }
            Err(crate::offline_cache::CacheError::NativeLinkDenied) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::NativeLinkDenied,
                ));
            }
        };
        let output_dir = source.job_dir().join("output");
        tokio::fs::create_dir(&output_dir).await.map_err(|_| {
            ModuleBuildProtocolError::Transport("could not create build output directory".into())
        })?;
        let output_files = crate::OutputDirectory::open(&output_dir)
            .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        let target_dir = source.job_dir().join("target");
        let home_dir = source.job_dir().join("home");
        for path in [&metadata_user_home, &metadata_target_dir] {
            tokio::fs::create_dir(path)
                .await
                .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        }
        source
            .verify_tree(execution_deadline)
            .await
            .map_err(ModuleBuildProtocolError::Transport)?;
        workspace.external_started = true;
        let metadata_result = self
            .cargo_metadata
            .inspect(
                source.source_dir(),
                request,
                &metadata_home,
                &metadata_user_home,
                &metadata_target_dir,
                execution_deadline,
            )
            .await;
        source
            .verify_tree(execution_deadline)
            .await
            .map_err(ModuleBuildProtocolError::Transport)?;
        match metadata_result {
            Ok(()) => {}
            Err(CargoMetadataError::DependencyPolicyDenied) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::DependencyPolicyDenied,
                ));
            }
            Err(CargoMetadataError::BuildScriptDenied) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::BuildScriptDenied,
                ));
            }
            Err(CargoMetadataError::NativeLinkDenied) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::NativeLinkDenied,
                ));
            }
            Err(CargoMetadataError::ResourceLimit) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::ResourceLimitExceeded,
                ));
            }
            Err(CargoMetadataError::NetworkPolicyDenied) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::NetworkPolicyDenied,
                ));
            }
            Err(CargoMetadataError::Internal(error)) => {
                return Err(ModuleBuildProtocolError::Transport(error));
            }
        }
        crate::policy::reject_cargo_config(source.source_dir()).map_err(|_| {
            ModuleBuildProtocolError::Transport(
                "Cargo project configuration changed before launch".into(),
            )
        })?;
        let cargo_cache_digest = cache_snapshot.digest();
        let prepared = {
            let seed_dir = seed_dir.clone();
            tokio::task::spawn_blocking(move || {
                let mut remaining = remaining_cache_budget;
                for path in [&metadata_home, &metadata_user_home, &metadata_target_dir] {
                    let retained = crate::materializer::validate_materialized_cache(
                        path, remaining,
                    )
                    .map_err(|error| match error {
                        DependencyMaterializationError::ResourceLimit => {
                            crate::offline_cache::CacheError::ResourceLimit
                        }
                        _ => crate::offline_cache::CacheError::Unverified,
                    })?;
                    remaining = remaining
                        .checked_sub(retained)
                        .ok_or(crate::offline_cache::CacheError::ResourceLimit)?;
                }
                let seed = cache_snapshot.stage_cache_seed(
                    &metadata_home,
                    &seed_dir,
                    remaining,
                    execution_deadline,
                )?;
                Ok::<_, crate::offline_cache::CacheError>((cache_snapshot, seed))
            })
            .await
            .map_err(|_| {
                ModuleBuildProtocolError::Transport("final offline cache copy unconfirmed".into())
            })?
        };
        if prepared.is_err() {
            source
                .verify_tree(execution_deadline)
                .await
                .map_err(ModuleBuildProtocolError::Transport)?;
        }
        let (cache_snapshot, seed) = match prepared {
            Ok(prepared) => prepared,
            Err(crate::offline_cache::CacheError::ResourceLimit) => {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::ResourceLimitExceeded,
                ));
            }
            Err(_) => {
                return Err(ModuleBuildProtocolError::Transport(
                    "offline cache changed during metadata".into(),
                ));
            }
        };
        let (cache_snapshot, seed) =
            verify_cache_seed(cache_snapshot, seed, execution_deadline).await?;
        let receipt_dir = workspace.root.join("supervisor-receipt");
        tokio::fs::create_dir(&receipt_dir).await.map_err(|_| {
            ModuleBuildProtocolError::Transport(
                "could not create supervisor receipt directory".into(),
            )
        })?;
        let receipt_files = crate::OutputDirectory::open(&receipt_dir)
            .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        // Do not inherit host metadata scratch. The launcher receives an
        // immutable seed and a separately empty writable Cargo home.
        for path in [&build_home, &home_dir, &target_dir] {
            tokio::fs::create_dir(path)
                .await
                .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        }
        crate::policy::reject_cargo_config(source.source_dir()).map_err(|_| {
            ModuleBuildProtocolError::Transport(
                "Cargo project configuration changed before OCI launch".into(),
            )
        })?;
        load_isolation_attestation(
            &self.isolation_attestation_path,
            self.job_runtime,
            &self.job_image_digest,
            &self.job_launcher_digest,
        )
        .map_err(ModuleBuildProtocolError::Transport)?;
        validate_fixed_program(
            &self.job_launcher_path,
            &self.job_launcher_digest,
            "module build OCI job launcher",
        )
        .map_err(ModuleBuildProtocolError::Transport)?;
        self.cargo_metadata
            .check_tool()
            .map_err(ModuleBuildProtocolError::Transport)?;
        output_files
            .ensure_current_path(&output_dir)
            .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        receipt_files
            .ensure_current_path(&receipt_dir)
            .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        let mut command = Command::new(&self.job_launcher_path);
        command
            .current_dir(source.job_dir())
            .env_clear()
            .env("RUSTOK_MODULE_BUILD_OCI_RUNTIME", self.job_runtime.as_str())
            .env(
                "RUSTOK_MODULE_BUILD_JOB_IMAGE_DIGEST",
                &self.job_image_digest,
            )
            .env("RUSTOK_MODULE_BUILD_REQUEST_DIGEST", request_digest)
            .env(
                "RUSTOK_MODULE_BUILD_EXECUTION_FENCE_DIGEST",
                execution_fence_digest,
            )
            .env(
                "RUSTOK_MODULE_BUILD_PROTOCOL_VERSION",
                request.protocol_version.to_string(),
            )
            .env(
                "RUSTOK_MODULE_BUILD_OCI_JOB_RECEIPT_PROTOCOL_VERSION",
                OCI_JOB_RECEIPT_PROTOCOL_VERSION.to_string(),
            )
            .env(
                "RUSTOK_MODULE_BUILD_COMPONENT_TARGET",
                &request.toolchain.component_target,
            )
            .env("RUSTOK_MODULE_BUILD_SOURCE_DIR", source.source_dir())
            .env("RUSTOK_MODULE_BUILD_OUTPUT_DIR", &output_dir)
            .env("RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR", &receipt_dir)
            .env(
                "RUSTOK_MODULE_BUILD_CARGO",
                self.cargo_metadata.cargo_path(),
            )
            .env(
                "RUSTOK_MODULE_BUILD_CARGO_DIGEST",
                self.cargo_metadata.cargo_digest(),
            )
            .env("RUSTC", self.cargo_metadata.rustc_path())
            .env(
                "RUSTOK_MODULE_BUILD_RUSTC_DIGEST",
                self.cargo_metadata.rustc_digest(),
            )
            .env(
                "RUSTOK_MODULE_BUILD_CARGO_CACHE_DIGEST",
                &cargo_cache_digest,
            )
            .env("RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED", &seed_dir)
            .env("CARGO_HOME", &build_home)
            .env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_TARGET_DIR", &target_dir)
            .env("CARGO_TERM_COLOR", "never")
            .env("HOME", &home_dir)
            .env("RUSTUP_TOOLCHAIN", &request.toolchain.rust_toolchain);
        source
            .verify_tree(execution_deadline)
            .await
            .map_err(ModuleBuildProtocolError::Transport)?;
        let output = run_process(
            &mut command,
            Some(request_json),
            execution_deadline,
            request.limits.output_bytes,
        )
        .await
        .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        if !output.status.success() {
            return Err(ModuleBuildProtocolError::Transport(
                "module build OCI job launcher exited unsuccessfully".into(),
            ));
        }
        // Even a matching launcher receipt may not settle a modified seed.
        // Verify the retained directory and exact input versions before any
        // result parsing, terminal receipt or publication.
        verify_cache_seed(cache_snapshot, seed, execution_deadline).await?;
        source
            .verify_tree(execution_deadline)
            .await
            .map_err(ModuleBuildProtocolError::Transport)?;
        output_files
            .ensure_current_path(&output_dir)
            .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        receipt_files
            .ensure_current_path(&receipt_dir)
            .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        verify_oci_job_receipt(
            &receipt_files,
            request,
            self.job_runtime,
            &self.job_image_digest,
            &OciBuildInputDigests {
                request: request_digest,
                cargo: self.cargo_metadata.cargo_digest(),
                rustc: self.cargo_metadata.rustc_digest(),
                execution_fence: execution_fence_digest,
                cargo_cache: &cargo_cache_digest,
                result: &oci_job_result_digest(&output.stdout),
            },
        )
        .await?;
        receipt_files
            .ensure_current_path(&receipt_dir)
            .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
        let mut result: ModuleBuildResult =
            serde_json::from_slice(&output.stdout).map_err(|_| {
                ModuleBuildProtocolError::Transport(
                    "OCI launcher returned malformed build result".into(),
                )
            })?;
        if result.publication.is_some() {
            return Err(ModuleBuildProtocolError::Transport(
                "module build OCI job launcher must not supply publication identity".to_string(),
            ));
        }
        result.validate_against(request)?;
        if matches!(&result.outcome, ModuleBuildOutcome::Succeeded) {
            match ComponentArtifactInspector::inspect(&output_files, request, &result).await {
                Ok(()) => {}
                Err(ComponentArtifactError::InspectionFailed) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::ComponentInspectionFailed,
                    ));
                }
                Err(ComponentArtifactError::ResourceLimit) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::ResourceLimitExceeded,
                    ));
                }
                Err(ComponentArtifactError::Internal(error)) => {
                    return Err(ModuleBuildProtocolError::Transport(error));
                }
            }
            match self
                .wit_contract
                .inspect(&output_files, request, &result, execution_deadline)
                .await
            {
                Ok(()) => {}
                Err(WitContractError::Mismatch) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::WitContractMismatch,
                    ));
                }
                Err(WitContractError::ResourceLimit) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::ResourceLimitExceeded,
                    ));
                }
                Err(WitContractError::Internal(error)) => {
                    return Err(ModuleBuildProtocolError::Transport(error));
                }
            }
            let descriptor = match artifact_descriptor.finalize(&output_files, &result).await {
                Ok(descriptor) => descriptor,
                Err(ArtifactDescriptorError::Invalid) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::ArtifactDescriptorInvalid,
                    ));
                }
                Err(ArtifactDescriptorError::ResourceLimit) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::ResourceLimitExceeded,
                    ));
                }
                Err(ArtifactDescriptorError::Internal(error)) => {
                    return Err(ModuleBuildProtocolError::Transport(error));
                }
            };
            match BuildEvidenceInspector::inspect(&output_files, request, &result).await {
                Ok(()) => {}
                Err(BuildEvidenceError::SbomInvalid) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::SbomGenerationFailed,
                    ));
                }
                Err(BuildEvidenceError::ProvenanceInvalid) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::ProvenanceGenerationFailed,
                    ));
                }
                Err(BuildEvidenceError::ResourceLimit) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::ResourceLimitExceeded,
                    ));
                }
                Err(BuildEvidenceError::Internal(error)) => {
                    return Err(ModuleBuildProtocolError::Transport(error));
                }
            }
            let publication_bundle = match PublicationBundleCollector::collect(
                &output_files,
                request,
                &result,
                descriptor,
            )
            .await
            {
                Ok(bundle) => bundle,
                Err(PublicationBundleError::Invalid) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::PublicationFailed,
                    ));
                }
                Err(PublicationBundleError::ResourceLimit) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::ResourceLimitExceeded,
                    ));
                }
                Err(PublicationBundleError::Internal(error)) => {
                    return Err(ModuleBuildProtocolError::Transport(error));
                }
            };
            output_files
                .ensure_current_path(&output_dir)
                .map_err(|error| ModuleBuildProtocolError::Transport(error.to_string()))?;
            let Some(publication_timeout) = remaining_timeout(execution_deadline)
                .map(|timeout| timeout.min(MAX_PUBLICATION_WINDOW))
            else {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::ResourceLimitExceeded,
                ));
            };
            if publication_timeout.is_zero() {
                return Ok(failed_result(
                    request,
                    ModuleBuildFailureCode::ResourceLimitExceeded,
                ));
            }
            let publication_limits = ArtifactAdmissionLimits {
                max_descriptor_bytes: ArtifactAdmissionLimits::default().max_descriptor_bytes,
                max_payload_bytes: request
                    .limits
                    .disk_bytes
                    .min(request.limits.memory_bytes / 4)
                    .min(64 * 1024 * 1024),
            };
            let receipt = match publish_signed_oci_artifact(
                self.registry_credentials.as_ref(),
                &self.signer,
                &self.publication_target,
                publication_bundle,
                publication_limits,
                publication_timeout,
                CREDENTIAL_LEASE_SAFETY_MARGIN,
            )
            .await
            {
                Ok(receipt) => receipt,
                Err(SignedOciArtifactPublicationError::Rejected) => {
                    return Ok(failed_result(
                        request,
                        ModuleBuildFailureCode::PublicationFailed,
                    ));
                }
                Err(SignedOciArtifactPublicationError::TimedOut) => {
                    return Err(ModuleBuildProtocolError::Transport(
                        "module artifact publication timed out".to_string(),
                    ));
                }
                Err(SignedOciArtifactPublicationError::Unavailable(error)) => {
                    return Err(ModuleBuildProtocolError::Transport(format!(
                        "module artifact publication infrastructure unavailable: {error}"
                    )));
                }
            };
            result.publication = Some(ModuleBuildPublicationReceipt {
                artifact: receipt.artifact,
                signature_manifest: receipt.signature_manifest,
                signature_authority: ModuleBuildSignatureAuthority::BuildService,
            });
            result.validate_against(request)?;
        }
        Ok(result)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalTerminalReceipt {
    protocol_version: u32,
    request_digest: String,
    scope_digest: String,
    result: ModuleBuildResult,
}

fn validate_terminal_result(
    result: &ModuleBuildResult,
    request: &ModuleBuildRequest,
) -> Result<(), ModuleBuildProtocolError> {
    result.validate_against(request)?;
    if matches!(result.outcome, ModuleBuildOutcome::Succeeded) && result.publication.is_none() {
        return Err(ModuleBuildProtocolError::InvalidResult);
    }
    Ok(())
}

fn persist_terminal_receipt(
    workspace: &AttemptWorkspace,
    result: &ModuleBuildResult,
    request_digest: &str,
    scope_digest: &str,
    deadline: Instant,
) -> Result<(), ModuleBuildProtocolError> {
    let bytes = serde_json::to_vec(&LocalTerminalReceipt {
        protocol_version: LOCAL_TERMINAL_RECEIPT_VERSION,
        request_digest: request_digest.into(),
        scope_digest: scope_digest.into(),
        result: result.clone(),
    })
    .map_err(|_| {
        ModuleBuildProtocolError::Transport("could not encode local terminal receipt".into())
    })?;
    if bytes.len() as u64 > MAX_TERMINAL_RECEIPT_BYTES {
        return Err(ModuleBuildProtocolError::Transport(
            "local terminal receipt exceeds limit".into(),
        ));
    }
    let unavailable = |_| {
        ModuleBuildProtocolError::Transport("local terminal receipt persistence unconfirmed".into())
    };
    workspace.verify_root().map_err(unavailable)?;
    let pending = workspace.pending_receipt.as_ref().ok_or_else(|| {
        ModuleBuildProtocolError::Transport("local terminal receipt reservation missing".into())
    })?;
    workspace
        .directory
        .publish_private_receipt(pending, TERMINAL_RECEIPT_FILE, &bytes, deadline)
        .map_err(unavailable)?;
    workspace.verify_root().map_err(unavailable)
}

fn load_terminal_receipt(
    workspace: &AttemptWorkspace,
    request: &ModuleBuildRequest,
    request_digest: &str,
    scope_digest: &str,
    deadline: Instant,
) -> Result<ModuleBuildResult, ModuleBuildProtocolError> {
    let unavailable = |_| ModuleBuildProtocolError::ReconciliationRequired;
    workspace.verify_root().map_err(unavailable)?;
    let bytes = workspace
        .directory
        .read_private_receipt(TERMINAL_RECEIPT_FILE, MAX_TERMINAL_RECEIPT_BYTES, deadline)
        .map_err(unavailable)?;
    workspace.verify_root().map_err(unavailable)?;
    let receipt: LocalTerminalReceipt = serde_json::from_slice(&bytes)
        .map_err(|_| ModuleBuildProtocolError::ReconciliationRequired)?;
    if receipt.protocol_version != LOCAL_TERMINAL_RECEIPT_VERSION
        || receipt.request_digest != request_digest
        || receipt.scope_digest != scope_digest
        || Instant::now() >= deadline
    {
        return Err(ModuleBuildProtocolError::ReconciliationRequired);
    }
    validate_terminal_result(&receipt.result, request)?;
    if Instant::now() >= deadline {
        return Err(ModuleBuildProtocolError::ReconciliationRequired);
    }
    Ok(receipt.result)
}

impl ModuleBuildWorkerReadiness for OciJobBuildWorker {
    fn is_ready(&self) -> bool {
        validate_fixed_program(
            &self.job_launcher_path,
            &self.job_launcher_digest,
            "module build OCI job launcher",
        )
        .is_ok()
            && matches!(
                self.job_runtime,
                OciJobRuntime::Gvisor | OciJobRuntime::Kata
            )
            && is_sha256_digest(&self.job_image_digest)
            && self.cargo_metadata.is_ready()
            && self.source_materializer.is_ready()
            && self.wit_contract.is_ready()
            && self
                .dependency_materializer
                .as_ref()
                .is_none_or(OciScopedDependencyMaterializer::is_ready)
            && self.registry_credentials.is_ready()
            && self.signer.is_ready()
            && load_isolation_attestation(
                &self.isolation_attestation_path,
                self.job_runtime,
                &self.job_image_digest,
                &self.job_launcher_digest,
            )
            .is_ok()
    }
}

impl OciJobIsolationAttestation {
    fn matches(&self, runtime: OciJobRuntime, image_digest: &str, launcher_digest: &str) -> bool {
        self.protocol_version == 2
            && self.runtime == runtime.as_str()
            && self.image_digest == image_digest
            && self.launcher_digest == launcher_digest
            && !self.privileged
            && !self.host_mounts
            && !self.container_socket
            && !self.host_pid
            && !self.host_network
            && !self.tenant_database_access
            && !self.general_platform_secret_access
            && self.network_mode == "none"
            && self.resource_limits
            && (1..=MAX_OCI_JOB_PID_LIMIT).contains(&self.pid_limit)
            && (1..=MAX_OCI_JOB_FILE_LIMIT).contains(&self.file_limit)
            && self.ephemeral_job
            && self.read_only_cargo_seed
            && self.private_writable_cargo_home
            && self.private_supervisor_receipt
    }
}

fn load_isolation_attestation(
    path: &Path,
    runtime: OciJobRuntime,
    image_digest: &str,
    launcher_digest: &str,
) -> Result<OciJobIsolationAttestation, String> {
    if !path.is_absolute() {
        return Err("RUSTOK_MODULE_BUILD_ISOLATION_ATTESTATION must be absolute".to_string());
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "module build isolation attestation path is invalid".to_string())?;
    let parent = path
        .parent()
        .ok_or_else(|| "module build isolation attestation path is invalid".to_string())?;
    let bytes = crate::OutputDirectory::open(parent)
        .and_then(|directory| directory.read(name, MAX_ISOLATION_ATTESTATION_BYTES))
        .map_err(|error| format!("module build isolation attestation cannot be read: {error}"))?;
    let attestation: OciJobIsolationAttestation = serde_json::from_slice(&bytes)
        .map_err(|error| format!("module build isolation attestation is invalid JSON: {error}"))?;
    if !is_sha256_digest(&attestation.image_digest)
        || !is_sha256_digest(&attestation.launcher_digest)
        || !attestation.matches(runtime, image_digest, launcher_digest)
    {
        return Err(
            "module build isolation attestation does not match the configured hardened job"
                .to_string(),
        );
    }
    Ok(attestation)
}

async fn verify_cache_seed(
    snapshot: crate::offline_cache::CacheSnapshot,
    seed: crate::offline_cache::CacheSeed,
    deadline: Instant,
) -> Result<
    (
        crate::offline_cache::CacheSnapshot,
        crate::offline_cache::CacheSeed,
    ),
    ModuleBuildProtocolError,
> {
    tokio::task::spawn_blocking(move || {
        snapshot.verify_seed(&seed, deadline)?;
        Ok::<_, crate::offline_cache::CacheError>((snapshot, seed))
    })
    .await
    .map_err(|_| {
        ModuleBuildProtocolError::Transport("OCI cache seed verification unconfirmed".into())
    })?
    .map_err(|_| {
        ModuleBuildProtocolError::Transport("OCI cache seed changed or cannot be verified".into())
    })
}

async fn verify_oci_job_receipt(
    receipt_dir: &crate::OutputDirectory,
    request: &ModuleBuildRequest,
    runtime: OciJobRuntime,
    image_digest: &str,
    inputs: &OciBuildInputDigests<'_>,
) -> Result<(), ModuleBuildProtocolError> {
    let receipt_dir = receipt_dir.clone();
    let bytes = tokio::task::spawn_blocking(move || {
        receipt_dir.read("oci-job-receipt.json", MAX_OCI_JOB_RECEIPT_BYTES)
    })
    .await
    .map_err(|_| ModuleBuildProtocolError::Transport("OCI job receipt read unconfirmed".into()))?
    .map_err(|error| {
        ModuleBuildProtocolError::Transport(format!("OCI job receipt unavailable: {error}"))
    })?;
    let receipt: OciJobReceipt = serde_json::from_slice(&bytes).map_err(|_| {
        ModuleBuildProtocolError::Transport("OCI job receipt has invalid JSON".into())
    })?;
    if !receipt.matches_request(request, runtime, image_digest, inputs) {
        return Err(ModuleBuildProtocolError::Transport(
            "OCI job receipt does not match the immutable build request".to_string(),
        ));
    }
    Ok(())
}

/// Binds OCI-job evidence to the exact canonical request bytes sent to its
/// fixed launcher, including every protocol field and future additive field.
fn oci_job_request_digest(request_json: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"rustok.module.build.oci-job-request.v1");
    hasher.update([0]);
    hasher.update((request_json.len() as u64).to_be_bytes());
    hasher.update(request_json);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

/// Bind the supervisor receipt to the exact result bytes emitted on stdout.
fn oci_job_result_digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"rustok.module.build.oci-result.v1\0");
    hasher.update(bytes);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn is_sha256_digest(value: &str) -> bool {
    value.len() == "sha256:".len() + 64
        && value.starts_with("sha256:")
        && value["sha256:".len()..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[derive(Debug, thiserror::Error)]
enum ScenarioContractError {
    #[error("scenario contract is invalid")]
    Invalid,
    #[error("scenario contract resource limit exceeded")]
    ResourceLimit,
    #[error("internal scenario contract failure: {0}")]
    Internal(String),
}

async fn validate_source_scenario(
    source_dir: &Path,
    scenario: &ModuleBuildScenario,
    declared_capabilities: &[rustok_sandbox::CapabilityName],
) -> Result<(), ScenarioContractError> {
    let path = source_dir.join(&scenario.source_path);
    let metadata =
        tokio::fs::symlink_metadata(&path)
            .await
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => ScenarioContractError::Invalid,
                _ => ScenarioContractError::Internal(error.to_string()),
            })?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() == 0 {
        return Err(ScenarioContractError::Invalid);
    }
    if metadata.len() > MAX_SCENARIO_BYTES {
        return Err(ScenarioContractError::ResourceLimit);
    }
    use tokio::io::AsyncReadExt;
    let mut bytes = Vec::new();
    tokio::fs::File::open(&path)
        .await
        .map_err(|error| ScenarioContractError::Internal(error.to_string()))?
        .take(MAX_SCENARIO_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|error| ScenarioContractError::Internal(error.to_string()))?;
    if bytes.len() as u64 > MAX_SCENARIO_BYTES {
        return Err(ScenarioContractError::ResourceLimit);
    }
    let parsed_scenario =
        LocalSandboxScenario::parse(&bytes).map_err(|_| ScenarioContractError::Invalid)?;
    let digest = parsed_scenario
        .canonical_digest()
        .map_err(|_| ScenarioContractError::Invalid)?;
    if digest != scenario.digest
        || parsed_scenario.policy.grants.iter().any(|grant| {
            !declared_capabilities
                .iter()
                .any(|declared| declared == &grant.name)
        })
    {
        return Err(ScenarioContractError::Invalid);
    }
    Ok(())
}

fn is_valid_oci_job_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'/' | b':' | b'=')
        })
}

fn remaining_timeout(deadline: Instant) -> Option<Duration> {
    deadline.checked_duration_since(Instant::now())
}

fn failed_result(
    request: &ModuleBuildRequest,
    failure: ModuleBuildFailureCode,
) -> ModuleBuildResult {
    ModuleBuildResult {
        protocol_version: request.protocol_version,
        request_id: request.request_id,
        tenant_id: request.context.tenant_id.unwrap_or(uuid::Uuid::nil()),
        attempt: request.attempt,
        outcome: ModuleBuildOutcome::Failed(failure),
        source_digest: request.source.digest.clone(),
        dependency_lock_digest: request.dependency_policy.lock_digest.clone(),
        toolchain_digest: request.toolchain.protocol_digest(),
        wit_digest: request.wit.protocol_digest(),
        component_digest: None,
        sbom_digest: None,
        provenance_digest: None,
        component_interface: None,
        evidence: ModuleBuildEvidence {
            log_reference: format!("worker://module-build/{}/log", request.request_id),
            policy_report_reference: format!("worker://module-build/{}/policy", request.request_id),
            validation_results: Vec::new(),
            scenario_comparison: None,
            diagnostics: vec![ModuleBuildDiagnostic {
                stage: failure.diagnostic_stage(),
                code: failure,
            }],
        },
        publication: None,
        metrics: ModuleBuildMetrics {
            duration_ms: 0,
            peak_memory_bytes: 0,
            output_bytes: 0,
        },
        retryable: false,
        next_action: ModuleBuildNextAction::ReviseSource,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        MAX_OCI_JOB_FILE_LIMIT, MAX_OCI_JOB_PID_LIMIT, OCI_JOB_RECEIPT_PROTOCOL_VERSION,
        OciJobIsolationAttestation, OciJobReceipt, OciJobRuntime, ScenarioContractError,
        is_sha256_digest, validate_source_scenario,
    };
    use rustok_modules::{
        MODULE_BUILD_PROTOCOL_VERSION, ModuleBuildAuthoring, ModuleBuildDependencyPolicy,
        ModuleBuildLimits, ModuleBuildNetworkPolicy, ModuleBuildRequest, ModuleBuildScenario,
        ModuleBuildSource, ModuleBuildToolchain, ModuleBuildValidationProfile,
        ModuleBuildWitContract, ModuleCommandContext,
    };
    use rustok_sandbox::{CapabilityName, LocalSandboxScenario};
    use std::{env, fs};
    use uuid::Uuid;

    #[test]
    fn sha256_digest_requires_canonical_lowercase_hex() {
        assert!(is_sha256_digest(&format!("sha256:{}", "a".repeat(64))));
        assert!(!is_sha256_digest(&format!("sha256:{}", "A".repeat(64))));
    }

    #[tokio::test]
    async fn source_scenario_must_be_digest_bound_and_subset_of_manifest_capabilities() {
        let root = env::temp_dir().join(format!("rustok-module-build-scenario-{}", Uuid::new_v4()));
        let scenario_path = root.join("tests/sandbox-scenario.json");
        fs::create_dir_all(scenario_path.parent().expect("scenario parent"))
            .expect("create scenario directory");
        let scenario_bytes = String::from_utf8(
            include_bytes!(
                "../../../utils/rustok-module-template/assets/tests/sandbox-scenario.json.template"
            )
            .to_vec(),
        )
        .expect("template is UTF-8")
        .replace("{{slug}}", "scenario_test");
        fs::write(&scenario_path, scenario_bytes).expect("write scenario");

        let scenario =
            LocalSandboxScenario::parse(&fs::read(&scenario_path).expect("read scenario"))
                .expect("parse scenario");
        let mut binding = ModuleBuildScenario {
            source_path: "tests/sandbox-scenario.json".to_string(),
            digest: scenario.canonical_digest().expect("scenario digest"),
        };
        let event_capability = CapabilityName::new("platform.events").expect("event capability");
        assert!(
            validate_source_scenario(&root, &binding, std::slice::from_ref(&event_capability))
                .await
                .is_ok()
        );

        binding.digest = format!("sha256:{}", "a".repeat(64));
        assert!(matches!(
            validate_source_scenario(&root, &binding, std::slice::from_ref(&event_capability))
                .await,
            Err(ScenarioContractError::Invalid)
        ));

        binding.digest = scenario.canonical_digest().expect("scenario digest");
        assert!(matches!(
            validate_source_scenario(&root, &binding, &[]).await,
            Err(ScenarioContractError::Invalid)
        ));
        fs::remove_dir_all(root).expect("remove scenario directory");
    }

    #[test]
    fn isolation_attestation_is_strict_and_bound_to_the_current_contract() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let value = serde_json::json!({
            "protocol_version": 2,
            "runtime": "gvisor",
            "image_digest": digest,
            "launcher_digest": format!("sha256:{}", "b".repeat(64)),
            "privileged": false,
            "host_mounts": false,
            "container_socket": false,
            "host_pid": false,
            "host_network": false,
            "tenant_database_access": false,
            "general_platform_secret_access": false,
            "network_mode": "none",
            "resource_limits": true,
            "pid_limit": 64,
            "file_limit": 4096,
            "ephemeral_job": true,
            "read_only_cargo_seed": true,
            "private_writable_cargo_home": true,
            "private_supervisor_receipt": true
        });
        let attestation: OciJobIsolationAttestation =
            serde_json::from_value(value.clone()).expect("valid attestation");
        let launcher_digest = format!("sha256:{}", "b".repeat(64));
        assert!(attestation.matches(OciJobRuntime::Gvisor, &digest, &launcher_digest));
        assert!(!attestation.matches(OciJobRuntime::Kata, &digest, &launcher_digest));
        assert!(!attestation.matches(
            OciJobRuntime::Gvisor,
            &digest,
            &format!("sha256:{}", "c".repeat(64)),
        ));

        let mut with_zero_pid_limit = value.clone();
        with_zero_pid_limit["pid_limit"] = serde_json::Value::from(0);
        let attestation_with_zero_pid_limit: OciJobIsolationAttestation =
            serde_json::from_value(with_zero_pid_limit).expect("syntactically valid attestation");
        assert!(!attestation_with_zero_pid_limit.matches(
            OciJobRuntime::Gvisor,
            &digest,
            &launcher_digest,
        ));

        let mut with_zero_file_limit = value.clone();
        with_zero_file_limit["file_limit"] = serde_json::Value::from(0);
        let attestation_with_zero_file_limit: OciJobIsolationAttestation =
            serde_json::from_value(with_zero_file_limit).expect("syntactically valid attestation");
        assert!(!attestation_with_zero_file_limit.matches(
            OciJobRuntime::Gvisor,
            &digest,
            &launcher_digest,
        ));

        let mut with_excessive_pid_limit = value.clone();
        with_excessive_pid_limit["pid_limit"] = serde_json::Value::from(MAX_OCI_JOB_PID_LIMIT + 1);
        let attestation_with_excessive_pid_limit: OciJobIsolationAttestation =
            serde_json::from_value(with_excessive_pid_limit)
                .expect("syntactically valid attestation");
        assert!(!attestation_with_excessive_pid_limit.matches(
            OciJobRuntime::Gvisor,
            &digest,
            &launcher_digest,
        ));

        let mut with_excessive_file_limit = value.clone();
        with_excessive_file_limit["file_limit"] =
            serde_json::Value::from(MAX_OCI_JOB_FILE_LIMIT + 1);
        let attestation_with_excessive_file_limit: OciJobIsolationAttestation =
            serde_json::from_value(with_excessive_file_limit)
                .expect("syntactically valid attestation");
        assert!(!attestation_with_excessive_file_limit.matches(
            OciJobRuntime::Gvisor,
            &digest,
            &launcher_digest,
        ));

        let mut with_tenant_database_access = value.clone();
        with_tenant_database_access["tenant_database_access"] = serde_json::Value::Bool(true);
        let attestation_with_tenant_database_access: OciJobIsolationAttestation =
            serde_json::from_value(with_tenant_database_access)
                .expect("attestation with tenant database access is syntactically valid");
        assert!(!attestation_with_tenant_database_access.matches(
            OciJobRuntime::Gvisor,
            &digest,
            &launcher_digest,
        ));

        let mut with_general_platform_secret_access = value.clone();
        with_general_platform_secret_access["general_platform_secret_access"] =
            serde_json::Value::Bool(true);
        let attestation_with_general_platform_secret_access: OciJobIsolationAttestation =
            serde_json::from_value(with_general_platform_secret_access)
                .expect("attestation with general platform secret access is syntactically valid");
        assert!(!attestation_with_general_platform_secret_access.matches(
            OciJobRuntime::Gvisor,
            &digest,
            &launcher_digest,
        ));

        for field in [
            "read_only_cargo_seed",
            "private_writable_cargo_home",
            "private_supervisor_receipt",
        ] {
            let mut missing = value.clone();
            missing.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<OciJobIsolationAttestation>(missing).is_err());
            let mut denied = value.clone();
            denied[field] = serde_json::Value::Bool(false);
            let denied: OciJobIsolationAttestation = serde_json::from_value(denied).unwrap();
            assert!(!denied.matches(OciJobRuntime::Gvisor, &digest, &launcher_digest));
        }
        let mut old = value.clone();
        old["protocol_version"] = 1.into();
        let old: OciJobIsolationAttestation = serde_json::from_value(old).unwrap();
        assert!(!old.matches(OciJobRuntime::Gvisor, &digest, &launcher_digest));

        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::symlink;
            let root = env::temp_dir().join(format!("rustok-attestation-{}", Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            let path = root.join("attestation");
            fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
            assert!(
                super::load_isolation_attestation(
                    &path,
                    OciJobRuntime::Gvisor,
                    &digest,
                    &launcher_digest
                )
                .is_ok()
            );
            let linked = root.join("linked");
            fs::hard_link(&path, &linked).unwrap();
            assert!(
                super::load_isolation_attestation(
                    &path,
                    OciJobRuntime::Gvisor,
                    &digest,
                    &launcher_digest
                )
                .is_err()
            );
            fs::remove_file(&linked).unwrap();
            symlink(&path, &linked).unwrap();
            assert!(
                super::load_isolation_attestation(
                    &linked,
                    OciJobRuntime::Gvisor,
                    &digest,
                    &launcher_digest
                )
                .is_err()
            );
            fs::remove_dir_all(root).unwrap();
        }
        let mut with_unknown_field = value;
        with_unknown_field["unreviewed_control"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<OciJobIsolationAttestation>(with_unknown_field).is_err());
    }

    #[test]
    fn oci_job_receipt_requires_the_complete_current_schema() {
        let receipt = serde_json::json!({
            "protocol_version": OCI_JOB_RECEIPT_PROTOCOL_VERSION,
            "request_id": "8ba1a4e8-229e-4a94-93d7-2a16c4b69f26",
            "source_digest": format!("sha256:{}", "a".repeat(64)),
            "scenario_digest": format!("sha256:{}", "b".repeat(64)),
            "attempt": 1,
            "dependency_lock_digest": format!("sha256:{}", "b".repeat(64)),
            "toolchain_digest": format!("sha256:{}", "c".repeat(64)),
            "wit_digest": format!("sha256:{}", "d".repeat(64)),
            "component_target": "wasm32-wasip2",
            "cargo_digest": format!("sha256:{}", "1".repeat(64)),
            "rustc_digest": format!("sha256:{}", "6".repeat(64)),
            "request_digest": format!("sha256:{}", "e".repeat(64)),
            "execution_fence_digest": format!("sha256:{}", "2".repeat(64)),
            "cargo_cache_digest": format!("sha256:{}", "4".repeat(64)),
            "result_digest": format!("sha256:{}", "7".repeat(64)),
            "runtime": "gvisor",
            "image_digest": format!("sha256:{}", "f".repeat(64)),
            "job_id": "module-build/8ba1a4e8-229e-4a94-93d7-2a16c4b69f26"
        });
        assert!(serde_json::from_value::<OciJobReceipt>(receipt.clone()).is_ok());

        let mut without_component_target = receipt.clone();
        without_component_target
            .as_object_mut()
            .expect("receipt object")
            .remove("component_target");
        assert!(serde_json::from_value::<OciJobReceipt>(without_component_target).is_err());

        let mut without_fence = receipt.clone();
        without_fence
            .as_object_mut()
            .unwrap()
            .remove("execution_fence_digest");
        assert!(serde_json::from_value::<OciJobReceipt>(without_fence).is_err());
        let mut without_cargo_digest = receipt.clone();
        without_cargo_digest
            .as_object_mut()
            .unwrap()
            .remove("cargo_digest");
        assert!(serde_json::from_value::<OciJobReceipt>(without_cargo_digest).is_err());

        let mut missing_cache = receipt.clone();
        missing_cache
            .as_object_mut()
            .unwrap()
            .remove("cargo_cache_digest");
        assert!(serde_json::from_value::<OciJobReceipt>(missing_cache).is_err());

        let mut without_result_digest = receipt.clone();
        without_result_digest
            .as_object_mut()
            .unwrap()
            .remove("result_digest");
        assert!(serde_json::from_value::<OciJobReceipt>(without_result_digest).is_err());

        let mut without_scenario_digest = receipt.clone();
        without_scenario_digest
            .as_object_mut()
            .expect("receipt object")
            .remove("scenario_digest");
        assert!(serde_json::from_value::<OciJobReceipt>(without_scenario_digest).is_err());

        let mut with_unknown_field = receipt;
        with_unknown_field["unreviewed_launcher_control"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<OciJobReceipt>(with_unknown_field).is_err());
    }

    pub(crate) fn fixture_request() -> ModuleBuildRequest {
        ModuleBuildRequest {
            protocol_version: MODULE_BUILD_PROTOCOL_VERSION,
            request_id: Uuid::parse_str("8ba1a4e8-229e-4a94-93d7-2a16c4b69f26")
                .expect("request id"),
            context: ModuleCommandContext {
                actor_id: Uuid::parse_str("509c6552-2bc5-4de8-9348-efa13a06d2cf")
                    .expect("actor id"),
                tenant_id: Some(
                    Uuid::parse_str("409c6552-2bc5-4de8-9348-efa13a06d2cf").expect("tenant id"),
                ),
                trace_id: "trace-oci-receipt".to_string(),
                correlation_id: Uuid::parse_str("309c6552-2bc5-4de8-9348-efa13a06d2cf")
                    .expect("correlation id"),
                idempotency_key: Uuid::parse_str("209c6552-2bc5-4de8-9348-efa13a06d2cf")
                    .expect("idempotency key"),
            },
            project_id: "target-binding".to_string(),
            source: ModuleBuildSource {
                reference: format!("cas://sha256:{}", "a".repeat(64)),
                digest: format!("sha256:{}", "a".repeat(64)),
            },
            scenario: ModuleBuildScenario {
                source_path: "tests/sandbox-scenario.json".to_string(),
                digest: format!("sha256:{}", "b".repeat(64)),
            },
            expected_module_slug: "target_binding".to_string(),
            expected_version: "1.0.0".to_string(),
            parent_release: None,
            runtime_abi: "rustok:module/runtime@1".to_string(),
            wit: ModuleBuildWitContract {
                world: "rustok:module/module-runtime".to_string(),
                version: "1.0.0".to_string(),
            },
            toolchain: ModuleBuildToolchain {
                rust_toolchain: "1.93.0".to_string(),
                component_target: "wasm32-wasip2".to_string(),
            },
            authoring: ModuleBuildAuthoring {
                sdk_version: "0.1.0".to_string(),
                template_version: "0.1.0".to_string(),
            },
            dependency_policy: ModuleBuildDependencyPolicy {
                lock_digest: format!("sha256:{}", "b".repeat(64)),
                allowed_registries: vec!["https://crates.io".to_string()],
                allow_git_dependencies: false,
                allow_build_scripts: false,
                allow_native_links: false,
            },
            limits: ModuleBuildLimits {
                cpu_cores: 1,
                memory_bytes: 512 * 1024 * 1024,
                disk_bytes: 2 * 1024 * 1024,
                process_limit: 1,
                output_bytes: 1024 * 1024,
                wall_clock_ms: 30_000,
            },
            network_policy: ModuleBuildNetworkPolicy::Denied,
            validation_profiles: vec![ModuleBuildValidationProfile::Test],
            attempt: 1,
        }
    }

    #[test]
    fn oci_job_receipt_rejects_a_different_component_target() {
        let request = fixture_request();
        let image_digest = format!("sha256:{}", "c".repeat(64));
        let request_digest = format!("sha256:{}", "d".repeat(64));
        let receipt = OciJobReceipt {
            protocol_version: OCI_JOB_RECEIPT_PROTOCOL_VERSION,
            request_id: request.request_id.to_string(),
            source_digest: request.source.digest.clone(),
            scenario_digest: request.scenario.digest.clone(),
            attempt: request.attempt,
            dependency_lock_digest: request.dependency_policy.lock_digest.clone(),
            toolchain_digest: request.toolchain.protocol_digest(),
            wit_digest: request.wit.protocol_digest(),
            component_target: request.toolchain.component_target.clone(),
            cargo_digest: format!("sha256:{}", "1".repeat(64)),
            rustc_digest: format!("sha256:{}", "6".repeat(64)),
            request_digest: request_digest.clone(),
            execution_fence_digest: format!("sha256:{}", "2".repeat(64)),
            cargo_cache_digest: format!("sha256:{}", "4".repeat(64)),
            result_digest: format!("sha256:{}", "7".repeat(64)),
            runtime: "gvisor".to_string(),
            image_digest: image_digest.clone(),
            job_id: "module-build/8ba1a4e8-229e-4a94-93d7-2a16c4b69f26".to_string(),
        };
        assert!(receipt.matches_request(
            &request,
            OciJobRuntime::Gvisor,
            &image_digest,
            &super::OciBuildInputDigests {
                request: &request_digest,
                cargo: &format!("sha256:{}", "1".repeat(64)),
                rustc: &format!("sha256:{}", "6".repeat(64)),
                execution_fence: &format!("sha256:{}", "2".repeat(64)),
                cargo_cache: &format!("sha256:{}", "4".repeat(64)),
                result: &format!("sha256:{}", "7".repeat(64)),
            },
        ));

        assert!(!receipt.matches_request(
            &request,
            OciJobRuntime::Gvisor,
            &image_digest,
            &super::OciBuildInputDigests {
                request: &request_digest,
                cargo: &format!("sha256:{}", "3".repeat(64)),
                rustc: &format!("sha256:{}", "6".repeat(64)),
                execution_fence: &format!("sha256:{}", "2".repeat(64)),
                cargo_cache: &format!("sha256:{}", "4".repeat(64)),
                result: &format!("sha256:{}", "7".repeat(64)),
            },
        ));
        assert!(!receipt.matches_request(
            &request,
            OciJobRuntime::Gvisor,
            &image_digest,
            &super::OciBuildInputDigests {
                request: &request_digest,
                cargo: &format!("sha256:{}", "1".repeat(64)),
                rustc: &format!("sha256:{}", "6".repeat(64)),
                execution_fence: &format!("sha256:{}", "3".repeat(64)),
                cargo_cache: &format!("sha256:{}", "4".repeat(64)),
                result: &format!("sha256:{}", "7".repeat(64)),
            },
        ));
        assert!(!receipt.matches_request(
            &request,
            OciJobRuntime::Gvisor,
            &image_digest,
            &super::OciBuildInputDigests {
                request: &request_digest,
                cargo: &format!("sha256:{}", "1".repeat(64)),
                rustc: &format!("sha256:{}", "6".repeat(64)),
                execution_fence: &format!("sha256:{}", "2".repeat(64)),
                cargo_cache: &format!("sha256:{}", "5".repeat(64)),
                result: &format!("sha256:{}", "7".repeat(64)),
            },
        ));
        assert!(!receipt.matches_request(
            &request,
            OciJobRuntime::Gvisor,
            &image_digest,
            &super::OciBuildInputDigests {
                request: &request_digest,
                cargo: &format!("sha256:{}", "1".repeat(64)),
                rustc: &format!("sha256:{}", "6".repeat(64)),
                execution_fence: &format!("sha256:{}", "2".repeat(64)),
                cargo_cache: &format!("sha256:{}", "4".repeat(64)),
                result: &format!("sha256:{}", "8".repeat(64)),
            },
        ));
        let old_receipt = OciJobReceipt {
            protocol_version: 7,
            ..receipt.clone()
        };
        assert!(!old_receipt.matches_request(
            &request,
            OciJobRuntime::Gvisor,
            &image_digest,
            &super::OciBuildInputDigests {
                request: &request_digest,
                cargo: &format!("sha256:{}", "1".repeat(64)),
                rustc: &format!("sha256:{}", "6".repeat(64)),
                execution_fence: &format!("sha256:{}", "2".repeat(64)),
                cargo_cache: &format!("sha256:{}", "4".repeat(64)),
                result: &format!("sha256:{}", "7".repeat(64)),
            },
        ));

        let receipt_with_substituted_scenario = OciJobReceipt {
            scenario_digest: format!("sha256:{}", "e".repeat(64)),
            ..receipt.clone()
        };
        assert!(!receipt_with_substituted_scenario.matches_request(
            &request,
            OciJobRuntime::Gvisor,
            &image_digest,
            &super::OciBuildInputDigests {
                request: &request_digest,
                cargo: &format!("sha256:{}", "1".repeat(64)),
                rustc: &format!("sha256:{}", "6".repeat(64)),
                execution_fence: &format!("sha256:{}", "2".repeat(64)),
                cargo_cache: &format!("sha256:{}", "4".repeat(64)),
                result: &format!("sha256:{}", "7".repeat(64)),
            },
        ));

        let receipt_with_native_target = OciJobReceipt {
            component_target: "x86_64-pc-windows-msvc".to_string(),
            ..receipt
        };
        assert!(!receipt_with_native_target.matches_request(
            &request,
            OciJobRuntime::Gvisor,
            &image_digest,
            &super::OciBuildInputDigests {
                request: &request_digest,
                cargo: &format!("sha256:{}", "1".repeat(64)),
                rustc: &format!("sha256:{}", "6".repeat(64)),
                execution_fence: &format!("sha256:{}", "2".repeat(64)),
                cargo_cache: &format!("sha256:{}", "4".repeat(64)),
                result: &format!("sha256:{}", "7".repeat(64)),
            },
        ));
    }

    #[tokio::test]
    async fn guest_output_cannot_substitute_supervisor_receipt_or_result_bytes() {
        let request = fixture_request();
        let root = env::temp_dir().join(format!("rustok-oci-receipt-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let output = root.join("guest-output");
        let supervisor = root.join("supervisor");
        fs::create_dir(&output).unwrap();
        fs::create_dir(&supervisor).unwrap();
        let supervisor_handle = crate::OutputDirectory::open(&supervisor).unwrap();
        let image = format!("sha256:{}", "c".repeat(64));
        let digest = format!("sha256:{}", "d".repeat(64));
        let cargo = format!("sha256:{}", "1".repeat(64));
        let rustc = format!("sha256:{}", "6".repeat(64));
        let fence = format!("sha256:{}", "2".repeat(64));
        let cache = format!("sha256:{}", "4".repeat(64));
        let stdout = br#"{"outcome":"failed"}"#;
        let result_digest = super::oci_job_result_digest(stdout);
        let receipt = serde_json::json!({
            "protocol_version": OCI_JOB_RECEIPT_PROTOCOL_VERSION,
            "request_id": request.request_id.to_string(),
            "source_digest": request.source.digest,
            "scenario_digest": request.scenario.digest,
            "attempt": request.attempt,
            "dependency_lock_digest": request.dependency_policy.lock_digest,
            "toolchain_digest": request.toolchain.protocol_digest(),
            "wit_digest": request.wit.protocol_digest(),
            "component_target": request.toolchain.component_target,
            "cargo_digest": cargo,
            "rustc_digest": rustc,
            "request_digest": digest,
            "execution_fence_digest": fence,
            "cargo_cache_digest": cache,
            "result_digest": result_digest,
            "runtime": "gvisor",
            "image_digest": image,
            "job_id": "job-1"
        });
        let expected = super::OciBuildInputDigests {
            request: &digest,
            cargo: &cargo,
            rustc: &rustc,
            execution_fence: &fence,
            cargo_cache: &cache,
            result: &result_digest,
        };
        let bytes = serde_json::to_vec(&receipt).unwrap();
        fs::write(output.join("oci-job-receipt.json"), &bytes).unwrap();
        assert!(
            super::verify_oci_job_receipt(
                &supervisor_handle,
                &request,
                OciJobRuntime::Gvisor,
                &image,
                &expected,
            )
            .await
            .is_err()
        );
        fs::write(supervisor.join("oci-job-receipt.json"), &bytes).unwrap();
        super::verify_oci_job_receipt(
            &supervisor_handle,
            &request,
            OciJobRuntime::Gvisor,
            &image,
            &expected,
        )
        .await
        .unwrap();
        let changed = super::oci_job_result_digest(br#"{"outcome":"succeeded"}"#);
        let substituted = super::OciBuildInputDigests {
            result: &changed,
            ..expected
        };
        assert!(
            super::verify_oci_job_receipt(
                &supervisor_handle,
                &request,
                OciJobRuntime::Gvisor,
                &image,
                &substituted,
            )
            .await
            .is_err()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_attempt_replay_requires_exact_completed_receipt_and_never_recreates_workspace() {
        use super::{
            AttemptWorkspace, failed_result, load_terminal_receipt, oci_job_request_digest,
            persist_terminal_receipt,
        };
        let request = fixture_request();
        request.validate().expect("owner-valid request fixture");
        let digest = oci_job_request_digest(&serde_json::to_vec(&request).unwrap());
        let root = env::temp_dir().join(format!("rustok-build-attempt-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let first = AttemptWorkspace::reserve(&root, request.request_id, request.attempt).unwrap();
        assert!(first.is_new);
        fs::write(first.job_dir.join("in-progress"), b"retain").unwrap();
        let second = AttemptWorkspace::reserve(&root, request.request_id, request.attempt).unwrap();
        assert!(!second.is_new);
        assert!(
            load_terminal_receipt(
                &second,
                &request,
                &digest,
                "scope",
                tokio::time::Instant::now() + std::time::Duration::from_secs(5)
            )
            .is_err()
        );
        assert_eq!(
            fs::read(first.job_dir.join("in-progress")).unwrap(),
            b"retain"
        );
        let result = failed_result(
            &request,
            rustok_modules::ModuleBuildFailureCode::UnsafeArchive,
        );
        result.validate_against(&request).unwrap();
        persist_terminal_receipt(
            &first,
            &result,
            &digest,
            "scope",
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(
            load_terminal_receipt(
                &second,
                &request,
                &digest,
                "scope",
                tokio::time::Instant::now() + std::time::Duration::from_secs(5)
            )
            .unwrap(),
            result
        );
        assert!(
            load_terminal_receipt(
                &second,
                &request,
                "wrong",
                "scope",
                tokio::time::Instant::now() + std::time::Duration::from_secs(5)
            )
            .is_err()
        );
        assert!(
            load_terminal_receipt(
                &second,
                &request,
                &digest,
                "foreign-scope",
                tokio::time::Instant::now() + std::time::Duration::from_secs(5)
            )
            .is_err()
        );
        assert!(
            persist_terminal_receipt(
                &first,
                &result,
                &digest,
                "scope",
                tokio::time::Instant::now() + std::time::Duration::from_secs(5)
            )
            .is_err()
        );
        let successor =
            AttemptWorkspace::reserve(&root, request.request_id, request.attempt + 1).unwrap();
        assert!(successor.is_new);
        assert_ne!(successor.job_dir, first.job_dir);
        assert!(first.job_dir.join("in-progress").exists());
        fs::create_dir(successor.root.join("metadata")).unwrap();
        fs::write(successor.root.join("metadata/cache"), b"unstarted").unwrap();
        successor.cleanup_unstarted(true).unwrap();
        assert!(successor.root.is_dir());
        assert!(!successor.root.join("metadata").exists());
        assert!(!successor.job_dir.exists());
        assert!(first.job_dir.join("in-progress").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn terminal_receipt_rejects_aliases_permissions_and_attempt_root_replacement() {
        use super::{
            AttemptWorkspace, TERMINAL_RECEIPT_FILE, failed_result, load_terminal_receipt,
            oci_job_request_digest, persist_terminal_receipt,
        };
        use std::{
            os::unix::fs::{PermissionsExt, symlink},
            time::Duration,
        };

        let request = fixture_request();
        let digest = oci_job_request_digest(&serde_json::to_vec(&request).unwrap());
        let root = env::temp_dir().join(format!("rustok-terminal-root-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let workspace =
            AttemptWorkspace::reserve(&root, request.request_id, request.attempt).unwrap();
        let deadline = || tokio::time::Instant::now() + Duration::from_secs(5);
        let result = failed_result(
            &request,
            rustok_modules::ModuleBuildFailureCode::UnsafeArchive,
        );
        let recover = |workspace: &AttemptWorkspace| {
            load_terminal_receipt(workspace, &request, &digest, "scope", deadline())
        };
        persist_terminal_receipt(&workspace, &result, &digest, "scope", deadline()).unwrap();
        let path = workspace.root.join(TERMINAL_RECEIPT_FILE);
        let bytes = fs::read(&path).unwrap();
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&path).unwrap().nlink(), 1);
        assert!(!workspace.root.join("terminal-result.pending").exists());
        assert_eq!(recover(&workspace).unwrap(), result);

        // Reject a link even when it contains the exact otherwise valid result.
        let alias = root.join("alias");
        fs::hard_link(&path, &alias).unwrap();
        assert!(recover(&workspace).is_err());
        fs::remove_file(&alias).unwrap();
        fs::rename(&path, &alias).unwrap();
        symlink(&alias, &path).unwrap();
        assert!(recover(&workspace).is_err());
        fs::remove_file(&path).unwrap();
        fs::rename(&alias, &path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(recover(&workspace).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            load_terminal_receipt(
                &workspace,
                &request,
                &digest,
                "scope",
                tokio::time::Instant::now()
            )
            .is_err()
        );
        assert_eq!(recover(&workspace).unwrap(), result);

        let moved = root.join("moved");
        fs::rename(&workspace.root, &moved).unwrap();
        fs::create_dir(&workspace.root).unwrap();
        fs::set_permissions(&workspace.root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&path, &bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            recover(&workspace).is_err(),
            "an equal-byte replacement root is not the reserved root"
        );
        assert!(
            persist_terminal_receipt(&workspace, &result, &digest, "scope", deadline()).is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read(moved.join(TERMINAL_RECEIPT_FILE)).unwrap(), bytes);
        assert!(workspace.cleanup_unstarted(false).is_err());
        assert!(path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn simultaneous_attempt_reservations_have_exactly_one_creator() {
        use super::AttemptWorkspace;
        let root = env::temp_dir().join(format!("rustok-build-race-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let id = Uuid::new_v4();
        let (a, b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| AttemptWorkspace::reserve(&root, id, 1).unwrap());
            let b = scope.spawn(|| AttemptWorkspace::reserve(&root, id, 1).unwrap());
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_ne!(a.is_new, b.is_new);
        assert_eq!(a.root, b.root);
        assert!(a.job_dir.is_dir());
        fs::create_dir(root.join(id.to_string())).unwrap();
        assert!(AttemptWorkspace::reserve(&root, id, 2).is_err());
        assert!(root.join(id.to_string()).is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn worker_retries_unstarted_source_failure_and_replays_exact_terminal_result() {
        use rustok_build_publication::{
            CommandRegistryCredentialBroker, CosignArtifactSigner, CosignSigningEnvironment,
            CosignSigningMode,
        };
        use rustok_modules::{
            ModuleBuildFailureCode, ModuleBuildOutcome, ModuleBuildWorker,
            ModuleBuildWorkerReadiness, OciArtifactPublicationTarget,
        };
        use sha2::{Digest, Sha256};
        use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
        let request = fixture_request();
        request.validate().unwrap();
        let fence = rustok_modules::ModuleBuildExecutionFence {
            claim_id: Uuid::new_v4(),
            revision: 2,
            tenant_id: request.context.tenant_id.unwrap(),
            request_id: request.request_id,
            attempt: request.attempt,
        };
        let root = env::temp_dir().join(format!("rustok-build-entrypoint-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        for name in ["source", "work", "cargo"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        let executable = root.join("pinned-tool");
        let script = b"#!/bin/sh\nexit 99\n";
        fs::write(&executable, script).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let tool_digest = format!("sha256:{}", hex::encode(Sha256::digest(script)));
        let wasm_tool = root.join("wasm-tools");
        fs::write(&wasm_tool, script).unwrap();
        fs::set_permissions(&wasm_tool, fs::Permissions::from_mode(0o700)).unwrap();
        let image_digest = format!("sha256:{}", "f".repeat(64));
        let isolation = root.join("isolation.json");
        fs::write(&isolation, serde_json::to_vec(&serde_json::json!({
            "protocol_version": 2, "runtime":"gvisor", "image_digest":image_digest,
            "launcher_digest":tool_digest, "privileged":false, "host_mounts":false,
            "container_socket":false, "host_pid":false, "host_network":false,
            "tenant_database_access":false, "general_platform_secret_access":false,
            "network_mode":"none", "resource_limits":true, "pid_limit":64, "file_limit":4096, "ephemeral_job":true,
            "read_only_cargo_seed":true, "private_writable_cargo_home":true, "private_supervisor_receipt":true
        })).unwrap()).unwrap();
        let metadata = crate::CargoMetadataInspector::new(
            executable.clone(),
            tool_digest.clone(),
            executable.clone(),
            tool_digest.clone(),
            root.join("cargo"),
        )
        .unwrap();
        fs::create_dir(root.join("metadata-home")).unwrap();
        fs::create_dir(root.join("metadata-target")).unwrap();
        assert!(matches!(
            metadata
                .inspect(
                    &root.join("source"),
                    &request,
                    &root.join("cargo"),
                    &root.join("metadata-home"),
                    &root.join("metadata-target"),
                    tokio::time::Instant::now() + Duration::from_secs(5)
                )
                .await,
            Err(crate::CargoMetadataError::Internal(_))
        ));
        let worker = super::OciJobBuildWorker::new(
            executable.clone(),
            tool_digest.clone(),
            OciJobRuntime::Gvisor,
            image_digest,
            root.join("work"),
            root.join("source"),
            crate::CargoMetadataInspector::new(
                executable.clone(),
                tool_digest.clone(),
                executable.clone(),
                tool_digest.clone(),
                root.join("cargo"),
            )
            .unwrap(),
            None,
            wasm_tool.clone(),
            tool_digest.clone(),
            OciArtifactPublicationTarget {
                registry: "registry.example".into(),
                repository: "modules/sample".into(),
            },
            Arc::new(
                CommandRegistryCredentialBroker::new(executable.clone(), tool_digest.clone())
                    .unwrap(),
            ),
            CosignArtifactSigner::new(
                executable,
                tool_digest,
                "awskms://fixture".into(),
                OciArtifactPublicationTarget {
                    registry: "registry.example".into(),
                    repository: "modules/sample".into(),
                },
                CosignSigningMode::TransparencyRequired,
                CosignSigningEnvironment::default(),
            )
            .unwrap(),
            Duration::from_secs(5),
            isolation,
        )
        .unwrap();
        assert!(matches!(
            worker
                .recover_completed(request.clone(), fence.clone())
                .await,
            Err(rustok_modules::ModuleBuildProtocolError::ReconciliationRequired)
        ));
        assert_eq!(fs::read_dir(root.join("work")).unwrap().count(), 0);
        assert!(
            worker
                .execute_build(request.clone(), fence.clone())
                .await
                .is_err()
        );
        assert_eq!(fs::read_dir(root.join("work")).unwrap().count(), 0);
        let blob = root
            .join("source")
            .join(format!("{}.tar", &request.source.digest[7..]));
        fs::write(&blob, b"wrong archive").unwrap();
        let result = worker
            .execute_build(request.clone(), fence.clone())
            .await
            .unwrap();
        assert_eq!(
            result.outcome,
            ModuleBuildOutcome::Failed(ModuleBuildFailureCode::SourceDigestMismatch)
        );
        fs::remove_file(blob).unwrap();
        assert_eq!(
            worker
                .execute_build(request.clone(), fence.clone())
                .await
                .unwrap(),
            result
        );
        assert_eq!(
            worker
                .recover_completed(request.clone(), fence.clone())
                .await
                .unwrap(),
            result
        );
        let mut wrong_fence = fence.clone();
        wrong_fence.claim_id = Uuid::new_v4();
        assert!(matches!(
            worker.recover_completed(request.clone(), wrong_fence).await,
            Err(rustok_modules::ModuleBuildProtocolError::ReconciliationRequired)
        ));
        assert!(worker.is_ready());
        fs::write(&wasm_tool, b"mutated").unwrap();
        assert!(!worker.is_ready());
        assert!(
            worker
                .execute_build(request.clone(), fence.clone())
                .await
                .is_err()
        );
        fs::write(&wasm_tool, script).unwrap();
        assert!(worker.is_ready());
        let mut changed = request;
        changed.context.trace_id = "changed".into();
        assert!(worker.execute_build(changed, fence.clone()).await.is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires real pinned Cargo and rustc; launcher is a local fixture, not OCI"]
    async fn worker_launcher_boundary_rejects_mutated_seed_and_guest_receipt() {
        use rustok_build_publication::{
            CommandRegistryCredentialBroker, CosignArtifactSigner, CosignSigningEnvironment,
            CosignSigningMode,
        };
        use rustok_build_source::{ArchiveLimits, CasArchivePublisher, SourceArchiveBuilder};
        use rustok_modules::{
            ModuleBuildExecutionFence, ModuleBuildFailureCode, ModuleBuildProtocolError,
            ModuleBuildWorker, OciArtifactPublicationTarget,
        };
        use sha2::{Digest, Sha256};
        use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
        let root = env::temp_dir().join(format!("rustok-launcher-boundary-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        for directory in ["source", "work", "cargo", "author/src", "author/tests"] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        let cargo = fs::canonicalize(env::var("RUSTOK_TEST_CARGO").unwrap()).unwrap();
        let rustc = fs::canonicalize(env::var("RUSTOK_TEST_RUSTC").unwrap()).unwrap();
        let digest = |bytes: &[u8]| format!("sha256:{}", hex::encode(Sha256::digest(bytes)));
        let cargo_digest = digest(&fs::read(&cargo).unwrap());
        let rustc_digest = digest(&fs::read(&rustc).unwrap());
        let mut version = std::process::Command::new(&rustc);
        version.env_clear().arg("--version");
        let version = crate::process::run_process(
            &mut version,
            None,
            tokio::time::Instant::now() + Duration::from_secs(5),
            4096,
        )
        .await
        .unwrap();
        assert!(version.status.success());
        let mut request = fixture_request();
        request.toolchain.rust_toolchain = std::str::from_utf8(&version.stdout)
            .unwrap()
            .split_ascii_whitespace()
            .nth(1)
            .unwrap()
            .to_owned();
        let author = root.join("author");
        fs::write(
            author.join("Cargo.toml"),
            br#"[package]
name = "module"
version = "1.0.0"
edition = "2024"
"#,
        )
        .unwrap();
        fs::write(author.join("src/lib.rs"), b"pub fn fixture() {}").unwrap();
        let lock = br#"version = 4
[[package]]
name = "module"
version = "1.0.0"
"#;
        fs::write(author.join("Cargo.lock"), lock).unwrap();
        request.dependency_policy.lock_digest = digest(lock);
        let scenario = include_str!(
            "../../../utils/rustok-module-template/assets/tests/sandbox-scenario.json.template"
        )
        .replace("{{slug}}", &request.expected_module_slug);
        fs::write(author.join(&request.scenario.source_path), &scenario).unwrap();
        request.scenario.digest = LocalSandboxScenario::parse(scenario.as_bytes())
            .unwrap()
            .canonical_digest()
            .unwrap();
        let manifest = serde_json::json!({
            "schema_version":rustok_modules::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
            "slug":request.expected_module_slug,"version":request.expected_version,
            "payload_kind":"wasm_component","module_kind":"optional",
            "runtime_abi":request.runtime_abi,"platform_compatibility":"^0.1","entrypoint":"run",
            "capabilities":["platform.events"]
        });
        fs::write(
            author.join(rustok_modules::MODULE_ARTIFACT_SOURCE_MANIFEST_FILE),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let limits = ArchiveLimits::new(128 * 1024, 64 * 1024, 32).unwrap();
        let archive = root.join("source.tar");
        let archived = SourceArchiveBuilder::new(limits)
            .write(&author, &archive)
            .unwrap();
        CasArchivePublisher::new(root.join("source"))
            .unwrap()
            .publish(&archive, &archived.source_digest, limits)
            .unwrap();
        request.source.digest = archived.source_digest;
        request.source.reference = format!("cas://{}", request.source.digest);
        let image = format!("sha256:{}", "f".repeat(64));
        let tool = root.join("unused-tool");
        let unused = b"#!/bin/sh
exit 99
";
        fs::write(&tool, unused).unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
        let tool_digest = digest(unused);
        for (mode, mutation, receipt_destination) in [
            ("valid", "", "RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR"),
            (
                "mutated",
                r#"printf 'changed' > "$RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED/extra"
"#,
                "RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR",
            ),
            (
                "source",
                r#"printf 'substitute' > "$RUSTOK_MODULE_BUILD_SOURCE_DIR/src/lib.rs"
"#,
                "RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR",
            ),
            ("guest", "", "RUSTOK_MODULE_BUILD_OUTPUT_DIR"),
        ] {
            request.request_id = Uuid::new_v4();
            let fence = ModuleBuildExecutionFence {
                claim_id: Uuid::new_v4(),
                revision: 2,
                tenant_id: request.context.tenant_id.unwrap(),
                request_id: request.request_id,
                attempt: request.attempt,
            };
            let result =
                super::failed_result(&request, ModuleBuildFailureCode::ResourceLimitExceeded);
            let stdout = serde_json::to_string(&result).unwrap();
            let result_digest = super::oci_job_result_digest(stdout.as_bytes());
            let mut cache_hash = Sha256::new();
            cache_hash.update(b"rustok.module.build.offline-cache.v1\0");
            cache_hash.update(request.dependency_policy.lock_digest.as_bytes());
            cache_hash.update([0]);
            let cache_digest = format!("sha256:{}", hex::encode(cache_hash.finalize()));
            let receipt = serde_json::json!({
                "protocol_version": OCI_JOB_RECEIPT_PROTOCOL_VERSION,
                "request_id": request.request_id.to_string(), "source_digest": request.source.digest,
                "scenario_digest": request.scenario.digest, "attempt": request.attempt,
                "dependency_lock_digest": request.dependency_policy.lock_digest,
                "toolchain_digest": request.toolchain.protocol_digest(), "wit_digest": request.wit.protocol_digest(),
                "component_target": request.toolchain.component_target,
                "cargo_digest": cargo_digest, "rustc_digest": rustc_digest,
                "request_digest": super::oci_job_request_digest(&serde_json::to_vec(&request).unwrap()),
                "execution_fence_digest": fence.protocol_digest(), "cargo_cache_digest": cache_digest,
                "result_digest": result_digest, "runtime": "gvisor", "image_digest": image,
                "job_id": format!("fixture-{mode}")
            });
            let launcher = root.join(format!("launcher-{mode}"));
            let script = format!(
                r#"#!/bin/sh
set -eu
/bin/cat >/dev/null
test "$CARGO_HOME" != "$RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED"
test "$RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR" != "$RUSTOK_MODULE_BUILD_OUTPUT_DIR"
test "$(/usr/bin/dirname "$RUSTOK_MODULE_BUILD_CARGO_CACHE_SEED")" != "$PWD"
test "$(/usr/bin/dirname "$RUSTOK_MODULE_BUILD_OCI_RECEIPT_DIR")" != "$PWD"
test -z "$(/bin/ls -A "$HOME")"
test -z "$(/bin/ls -A "$CARGO_TARGET_DIR")"
test -z "$(/bin/ls -A "$CARGO_HOME")"
{mutation}printf '%s' '{receipt}' > "${receipt_destination}/oci-job-receipt.json"
printf '%s' '{stdout}'
"#,
            );
            fs::write(&launcher, &script).unwrap();
            fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
            let launcher_digest = digest(script.as_bytes());
            let isolation = root.join(format!("isolation-{mode}.json"));
            fs::write(&isolation, serde_json::to_vec(&serde_json::json!({
                "protocol_version":2, "runtime":"gvisor", "image_digest":image,
                "launcher_digest":launcher_digest, "privileged":false, "host_mounts":false,
                "container_socket":false, "host_pid":false, "host_network":false,
                "tenant_database_access":false, "general_platform_secret_access":false,
                "network_mode":"none", "resource_limits":true, "pid_limit":64, "file_limit":4096,
                "ephemeral_job":true, "read_only_cargo_seed":true,
                "private_writable_cargo_home":true, "private_supervisor_receipt":true
            })).unwrap()).unwrap();
            let worker = super::OciJobBuildWorker::new(
                launcher,
                launcher_digest,
                OciJobRuntime::Gvisor,
                image.clone(),
                root.join("work"),
                root.join("source"),
                crate::CargoMetadataInspector::new(
                    cargo.clone(),
                    cargo_digest.clone(),
                    rustc.clone(),
                    rustc_digest.clone(),
                    root.join("cargo"),
                )
                .unwrap(),
                None,
                tool.clone(),
                tool_digest.clone(),
                OciArtifactPublicationTarget {
                    registry: "registry.example".into(),
                    repository: "modules/sample".into(),
                },
                Arc::new(
                    CommandRegistryCredentialBroker::new(tool.clone(), tool_digest.clone())
                        .unwrap(),
                ),
                CosignArtifactSigner::new(
                    tool.clone(),
                    tool_digest.clone(),
                    "awskms://fixture".into(),
                    OciArtifactPublicationTarget {
                        registry: "registry.example".into(),
                        repository: "modules/sample".into(),
                    },
                    CosignSigningMode::TransparencyRequired,
                    CosignSigningEnvironment::default(),
                )
                .unwrap(),
                Duration::from_secs(30),
                isolation,
            )
            .unwrap();
            let observed = worker.execute_build(request.clone(), fence.clone()).await;
            if mode == "valid" {
                assert_eq!(observed.unwrap(), result);
                assert!(
                    root.join("work")
                        .join(format!(
                            "{}-attempt-{}",
                            request.request_id, request.attempt
                        ))
                        .join("supervisor-receipt/oci-job-receipt.json")
                        .is_file()
                );
                assert_eq!(
                    worker
                        .recover_completed(request.clone(), fence.clone())
                        .await
                        .unwrap(),
                    result
                );
            } else {
                let expected_error = match mode {
                    "mutated" => "OCI cache seed",
                    "source" => "source tree changed",
                    _ => "OCI job receipt",
                };
                assert!(
                    matches!(&observed, Err(ModuleBuildProtocolError::Transport(message)) if message.contains(expected_error)),
                    "{mode}: expected {expected_error}, got {observed:?}"
                );
                assert!(matches!(
                    worker.recover_completed(request.clone(), fence).await,
                    Err(ModuleBuildProtocolError::ReconciliationRequired)
                ));
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn dependency_source_and_final_build_source_are_independently_materialized() {
        use rustok_build_source::{ArchiveLimits, CasArchivePublisher, SourceArchiveBuilder};
        use std::time::Duration;
        let root =
            env::temp_dir().join(format!("rustok-build-source-partition-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        for name in ["cas", "work", "author", "cargo"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        fs::write(root.join("author/code.rs"), b"immutable").unwrap();
        let limits = ArchiveLimits::new(10240, 1024, 4).unwrap();
        let archive = root.join("archive.tar");
        let receipt = SourceArchiveBuilder::new(limits)
            .write(&root.join("author"), &archive)
            .unwrap();
        CasArchivePublisher::new(root.join("cas"))
            .unwrap()
            .publish(&archive, &receipt.source_digest, limits)
            .unwrap();
        let mut request = fixture_request();
        request.source.reference = format!("cas://{}", receipt.source_digest);
        request.source.digest = receipt.source_digest;
        request.validate().unwrap();
        let materializer =
            crate::SourceMaterializer::new(root.join("cas"), root.join("work")).unwrap();
        assert!(crate::SourceMaterializer::new(root.join("cas"), root.clone()).is_err());
        assert!(materializer.validate_cache_root(&root.join("cas")).is_err());
        assert!(
            materializer
                .validate_cache_root(&root.join("work/cargo"))
                .is_err()
        );
        assert!(
            materializer
                .validate_cache_root(&root.join("cargo"))
                .is_ok()
        );
        let mut workspace = materializer.reserve(&request).await.unwrap();
        let dependency = materializer
            .materialize_dependency_source(
                &request,
                &workspace,
                tokio::time::Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_eq!(dependency.extracted_bytes(), 9);
        assert!(!workspace.job_dir.join("source").exists());
        // A preparation tool can mutate its own copy without determining the
        // source bytes passed to the subsequent isolated build launcher.
        fs::write(dependency.source_dir().join("code.rs"), b"substitute").unwrap();
        assert!(
            dependency
                .verify_tree(tokio::time::Instant::now() + Duration::from_secs(5))
                .await
                .is_err()
        );
        workspace.external_started = true;
        let final_source = materializer
            .materialize(
                &request,
                &workspace,
                tokio::time::Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap();
        assert_ne!(dependency.source_dir(), final_source.source_dir());
        assert_eq!(
            fs::read(final_source.source_dir().join("code.rs")).unwrap(),
            b"immutable"
        );
        assert_eq!(final_source.extracted_bytes(), dependency.extracted_bytes());
        final_source
            .verify_tree(tokio::time::Instant::now() + Duration::from_secs(5))
            .await
            .unwrap();
        assert!(
            materializer
                .materialize(
                    &request,
                    &workspace,
                    tokio::time::Instant::now() + Duration::from_secs(5)
                )
                .await
                .is_err()
        );
        assert!(workspace.cleanup_unstarted(false).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn metadata_refuses_new_ancestor_config_and_uses_private_paths() {
        use sha2::{Digest, Sha256};
        use std::os::unix::fs::PermissionsExt;
        let root = env::temp_dir().join(format!("rustok-metadata-isolation-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        for path in ["source", "cargo", "home", "target", ".cargo"] {
            fs::create_dir(root.join(path)).unwrap();
        }
        let tool = root.join("cargo-metadata");
        let script =
            b"#!/bin/sh\nprintf '%s|%s' \"$HOME\" \"$CARGO_TARGET_DIR\" > metadata-paths\n";
        fs::write(&tool, script).unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
        let rustc = root.join("rustc");
        let rustc_script = b"#!/bin/sh\nprintf 'rustc 1.93.0 (fixture)\n'\n";
        fs::write(&rustc, rustc_script).unwrap();
        fs::set_permissions(&rustc, fs::Permissions::from_mode(0o700)).unwrap();
        let inspector = crate::CargoMetadataInspector::new(
            tool,
            format!("sha256:{}", hex::encode(Sha256::digest(script))),
            rustc,
            format!("sha256:{}", hex::encode(Sha256::digest(rustc_script))),
            root.join("cargo"),
        )
        .unwrap();
        let mut request = fixture_request();
        let source = root.join("source");
        let lock = b"[[package]]\nname = \"target_binding\"\nversion = \"1.0.0\"\n";
        fs::write(source.join("Cargo.lock"), lock).unwrap();
        request.dependency_policy.lock_digest =
            format!("sha256:{}", hex::encode(Sha256::digest(lock)));
        let home = root.join("home");
        let target = root.join("target");
        let cargo = root.join("cargo");
        fs::write(root.join(".cargo/config.toml"), b"[build]").unwrap();
        assert!(
            inspector
                .inspect(
                    &source,
                    &request,
                    &cargo,
                    &home,
                    &target,
                    tokio::time::Instant::now() + std::time::Duration::from_secs(5)
                )
                .await
                .is_err()
        );
        assert!(!source.join("metadata-paths").exists());
        fs::remove_file(root.join(".cargo/config.toml")).unwrap();
        // Stub's empty metadata is rejected, but the observed paths establish
        // that even this failed host invocation did not use the worker HOME.
        assert!(
            inspector
                .inspect(
                    &source,
                    &request,
                    &cargo,
                    &home,
                    &target,
                    tokio::time::Instant::now() + std::time::Duration::from_secs(5)
                )
                .await
                .is_err()
        );
        assert_eq!(
            fs::read_to_string(source.join("metadata-paths")).unwrap(),
            format!("{}|{}", home.display(), target.display())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn materializer_requires_exact_attempt_and_reports_only_confirmed_denial() {
        use crate::{DependencyMaterializationError, OciScopedDependencyMaterializer};
        use sha2::{Digest, Sha256};
        use std::{os::unix::fs::PermissionsExt, time::Duration};
        let mut request = fixture_request();
        let endpoints = vec!["https://crates.io".to_string()];
        request.network_policy = ModuleBuildNetworkPolicy::ScopedDependencyMaterialization {
            endpoints: endpoints.clone(),
        };
        request.validate().unwrap();
        let fence_digest = format!("sha256:{}", "d".repeat(64));
        let root = env::temp_dir().join(format!("rustok-materializer-receipt-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let source = root.join("source");
        fs::create_dir(&source).unwrap();
        for (index, attempt, outcome) in [
            (0, request.attempt, "materialized"),
            (1, request.attempt + 1, "materialized"),
            (2, request.attempt, "endpoint_denied"),
            (3, request.attempt, "materialized"),
            (4, request.attempt, "materialized"),
        ] {
            let job = root.join(format!("job-{index}"));
            fs::create_dir(&job).unwrap();
            let program = root.join(format!("materializer-{index}"));
            let receipt = serde_json::json!({
                "protocol_version":3,
                "execution_fence_digest": if index == 3 { format!("sha256:{}", "e".repeat(64)) } else { fence_digest.clone() },
                "request_digest":"__REQUEST_DIGEST__",
                "request_id":request.request_id.to_string(),
                "attempt":attempt,
                "source_digest":request.source.digest,
                "dependency_lock_digest":request.dependency_policy.lock_digest,
                "endpoints":endpoints,
                "outcome":outcome,
            })
            .to_string();
            let (prefix, suffix) = receipt.split_once("__REQUEST_DIGEST__").unwrap();
            let populate = if index == 4 {
                "printf 'too-large' > \"$RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_CARGO_HOME/package\""
            } else {
                ""
            };
            let script = format!(
                r#"#!/bin/sh
/bin/cat >/dev/null
{populate}
printf '%s%s%s' '{prefix}' "$RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_REQUEST_DIGEST" '{suffix}'
"#
            );
            fs::write(&program, &script).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            let digest = format!("sha256:{}", hex::encode(Sha256::digest(script.as_bytes())));
            let materializer =
                OciScopedDependencyMaterializer::new(program.clone(), digest).unwrap();
            let actual = materializer
                .materialize(
                    &source,
                    &job,
                    &request,
                    &fence_digest,
                    if index == 4 {
                        4
                    } else {
                        request.limits.disk_bytes
                    },
                    tokio::time::Instant::now() + Duration::from_secs(5),
                )
                .await;
            match index {
                0 => assert_eq!(actual.unwrap(), job.join("materialized-cargo-home")),
                1 | 3 => assert!(matches!(
                    actual,
                    Err(DependencyMaterializationError::Internal(_))
                )),
                4 => assert!(matches!(
                    actual,
                    Err(DependencyMaterializationError::ResourceLimit)
                )),
                _ => assert!(matches!(
                    actual,
                    Err(DependencyMaterializationError::EndpointDenied)
                )),
            }
            fs::write(program, b"mutated").unwrap();
            assert!(!materializer.is_ready());
        }
        fs::remove_dir_all(root).unwrap();
    }
}
