use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use rustok_distribution::{GeneratedStaticDistributionManifest, generate_static_distribution};
use rustok_modules::{
    ModuleStaticDistributionBuildEvidence, ModuleStaticDistributionCompletionOutcome,
    ModuleStaticDistributionExecutor, ModuleStaticDistributionExecutorError,
    ModuleStaticDistributionExecutorReadiness, ModuleStaticDistributionWorkItem,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    StaticDistributionJobConfig,
    fixed_process::{FixedCommandOutcome, run_fixed_command, validate_process_host},
    job::write_attempt_marker,
};

const JOB_REQUEST_FILE: &str = "job-request.json";
const GENERATED_MANIFEST_FILE: &str = "static-distribution.json";
const CARGO_DEPENDENCIES_FILE: &str = "cargo-dependencies.toml";
const REGISTRY_SOURCE_FILE: &str = "generated-promotions.rs";
const JOB_RECEIPT_FILE: &str = "job-receipt.json";
const LAUNCH_STARTED_FILE: &str = "launcher-started";
const LAUNCH_SETTLED_FILE: &str = "launcher-settled";
const DIGEST_BYTES: u64 = 71;
const MAX_JOB_INPUT_BYTES: u64 = 2 * 1024 * 1024;
const MAX_JOB_RECEIPT_BYTES: u64 = 128 * 1024;
const MAX_REFERENCE_BYTES: usize = 512;
const MAX_FAILURE_CODE_BYTES: usize = 128;
const MAX_FAILURE_DETAIL_BYTES: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticDistributionJobRequest {
    pub contract: String,
    pub distribution_build_id: Uuid,
    pub claim_id: Uuid,
    pub attempt_number: u32,
    pub composition_revision: u64,
    pub composition_digest: String,
    pub generated_output_digest: String,
    pub runner_digest: String,
    pub job_config_digest: String,
    pub toolchain_digest: String,
    pub build_target: String,
    pub work_item: ModuleStaticDistributionWorkItem,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticDistributionJobReceipt {
    pub contract: String,
    pub distribution_build_id: Uuid,
    pub claim_id: Uuid,
    pub attempt_number: u32,
    pub composition_revision: u64,
    pub composition_digest: String,
    pub generated_output_digest: String,
    pub job_request_digest: String,
    pub runner_digest: String,
    pub job_config_digest: String,
    pub toolchain_digest: String,
    pub build_target: String,
    pub outcome: ModuleStaticDistributionCompletionOutcome,
}

pub struct StaticDistributionWorker {
    launcher_path: PathBuf,
    launcher_digest: String,
    job_config_path: PathBuf,
    job_config_digest: String,
    work_root: PathBuf,
    toolchain_digest: String,
    build_target: String,
    execution_timeout: Duration,
    active_jobs: Arc<Mutex<HashSet<PathBuf>>>,
}

impl std::fmt::Debug for StaticDistributionWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaticDistributionWorker")
            .field("launcher_path", &self.launcher_path)
            .field("launcher_digest", &self.launcher_digest)
            .field("job_config_path", &self.job_config_path)
            .field("job_config_digest", &self.job_config_digest)
            .field("work_root", &self.work_root)
            .field("toolchain_digest", &self.toolchain_digest)
            .field("build_target", &self.build_target)
            .field("execution_timeout", &self.execution_timeout)
            .finish_non_exhaustive()
    }
}

impl StaticDistributionWorker {
    pub fn from_env(execution_timeout: Duration) -> Result<Self, String> {
        required_text("RUSTOK_INSTANCE_ROOT", 4_096)?;
        let layout = rustok_runtime::resolve_instance_layout_from_environment()
            .map_err(|error| error.to_string())?;
        let launcher_path =
            required_instance_path(&layout, "RUSTOK_STATIC_DISTRIBUTION_JOB_LAUNCHER")?;
        let launcher_digest = required_digest("RUSTOK_STATIC_DISTRIBUTION_JOB_LAUNCHER_DIGEST")?;
        let job_config_path =
            required_instance_path(&layout, "RUSTOK_STATIC_DISTRIBUTION_JOB_CONFIG")?;
        let job_config_digest = required_digest("RUSTOK_STATIC_DISTRIBUTION_JOB_CONFIG_DIGEST")?;
        let work_root = layout.static_distribution_work();
        let toolchain_digest = required_digest("RUSTOK_STATIC_DISTRIBUTION_TOOLCHAIN_DIGEST")?;
        let build_target = required_text("RUSTOK_STATIC_DISTRIBUTION_BUILD_TARGET", 128)?;
        Self::new(
            launcher_path,
            launcher_digest,
            job_config_path,
            job_config_digest,
            work_root,
            toolchain_digest,
            build_target,
            execution_timeout,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        launcher_path: PathBuf,
        launcher_digest: String,
        job_config_path: PathBuf,
        job_config_digest: String,
        work_root: PathBuf,
        toolchain_digest: String,
        build_target: String,
        execution_timeout: Duration,
    ) -> Result<Self, String> {
        validate_config_inputs(
            &launcher_path,
            &launcher_digest,
            &job_config_path,
            &job_config_digest,
            &work_root,
            &toolchain_digest,
            &build_target,
            execution_timeout,
        )?;
        let launcher_path = canonical_path(&launcher_path, "job launcher")?;
        let job_config_path = canonical_path(&job_config_path, "job config")?;
        let work_root = canonical_path(&work_root, "work root")?;
        let worker = Self {
            launcher_path,
            launcher_digest,
            job_config_path,
            job_config_digest,
            work_root,
            toolchain_digest,
            build_target,
            execution_timeout,
            active_jobs: Arc::new(Mutex::new(HashSet::new())),
        };
        worker.validate_runtime()?;
        Ok(worker)
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_for_test(
        launcher_path: PathBuf,
        launcher_digest: String,
        job_config_path: PathBuf,
        job_config_digest: String,
        work_root: PathBuf,
        toolchain_digest: String,
        build_target: String,
        execution_timeout: Duration,
    ) -> Self {
        Self {
            launcher_path,
            launcher_digest,
            job_config_path,
            job_config_digest,
            work_root,
            toolchain_digest,
            build_target,
            execution_timeout,
            active_jobs: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    fn validate_runtime(&self) -> Result<(), String> {
        validate_process_host()?;
        validate_regular_file(&self.launcher_path, "job launcher")?;
        validate_regular_file(&self.job_config_path, "job config")?;
        validate_directory(&self.work_root, "work root")?;
        verify_file_digest(&self.launcher_path, &self.launcher_digest, "job launcher")?;
        verify_file_digest(&self.job_config_path, &self.job_config_digest, "job config")?;
        let job_config =
            StaticDistributionJobConfig::load(&self.job_config_path, &self.job_config_digest)
                .map_err(|error| error.to_string())?;
        if job_config.toolchain_digest != self.toolchain_digest
            || job_config.build_target != self.build_target
            || job_config.command_timeout() > self.execution_timeout
        {
            return Err(
                "static distribution worker and job config execution identities differ".to_string(),
            );
        }
        Ok(())
    }

    fn validate_work_item(
        &self,
        work_item: &ModuleStaticDistributionWorkItem,
    ) -> Result<(), ModuleStaticDistributionExecutorError> {
        work_item
            .validate()
            .map_err(|error| ModuleStaticDistributionExecutorError::Rejected(error.to_string()))?;
        if work_item.build.toolchain_digest != self.toolchain_digest
            || work_item.build.build_target != self.build_target
        {
            return Err(ModuleStaticDistributionExecutorError::Rejected(
                "work item does not match the deployment-pinned toolchain and target".to_string(),
            ));
        }
        Ok(())
    }

    fn acquire_job_directory(
        &self,
        request: &StaticDistributionJobRequest,
    ) -> Result<(PathBuf, ActiveJobGuard), ModuleStaticDistributionExecutorError> {
        let job_dir = self.work_root.join(format!(
            "{}-{}-{}",
            request.distribution_build_id, request.attempt_number, request.claim_id
        ));
        prepare_job_directory(&self.work_root, &job_dir)
            .map_err(ModuleStaticDistributionExecutorError::Transport)?;
        let guard = ActiveJobGuard::acquire(self.active_jobs.clone(), job_dir.clone())
            .map_err(ModuleStaticDistributionExecutorError::Transport)?;
        Ok((job_dir, guard))
    }

    async fn execute_inner(
        &self,
        work_item: ModuleStaticDistributionWorkItem,
    ) -> Result<ModuleStaticDistributionCompletionOutcome, ModuleStaticDistributionExecutorError>
    {
        self.validate_work_item(&work_item)?;
        self.validate_runtime()
            .map_err(ModuleStaticDistributionExecutorError::Transport)?;
        let generated = generate_static_distribution(&work_item)
            .map_err(|error| ModuleStaticDistributionExecutorError::Rejected(error.to_string()))?;
        let (request, request_bytes) = self.build_job_request(&work_item, &generated)?;
        let request_digest = digest_bytes(&request_bytes);
        let (job_dir, _active_job) = self.acquire_job_directory(&request)?;
        let paths = prepare_job_inputs(&job_dir, &request_bytes, &generated)?;

        self.execute_attempt(
            &job_dir,
            &paths,
            &request,
            &request_digest,
            &generated.manifest,
        )
        .await
    }

    async fn execute_attempt(
        &self,
        job_dir: &Path,
        paths: &JobInputPaths,
        request: &StaticDistributionJobRequest,
        request_digest: &str,
        manifest: &GeneratedStaticDistributionManifest,
    ) -> Result<ModuleStaticDistributionCompletionOutcome, ModuleStaticDistributionExecutorError>
    {
        let attempt = AttemptLaunch::new(job_dir);
        if let Some(expected_digest) = attempt
            .replay_digest(request_digest)
            .map_err(ModuleStaticDistributionExecutorError::Transport)?
        {
            let (outcome, actual_digest) =
                load_and_validate_receipt(&paths.receipt_path, request, request_digest, manifest)?;
            if actual_digest != expected_digest {
                return Err(ModuleStaticDistributionExecutorError::Transport(
                    "job receipt changed after observed launcher settlement".into(),
                ));
            }
            return Ok(outcome);
        }
        attempt
            .begin(&paths.receipt_path, request_digest)
            .map_err(ModuleStaticDistributionExecutorError::Transport)?;
        run_launcher_command(
            &self.launcher_path,
            &self.job_config_path,
            job_dir,
            paths,
            self.execution_timeout,
        )
        .await?;
        let (outcome, digest) =
            load_and_validate_receipt(&paths.receipt_path, request, request_digest, manifest)?;
        attempt
            .record_settlement(&digest)
            .map_err(ModuleStaticDistributionExecutorError::Transport)?;
        Ok(outcome)
    }

    fn build_job_request(
        &self,
        work_item: &ModuleStaticDistributionWorkItem,
        generated: &rustok_distribution::GeneratedStaticDistributionFiles,
    ) -> Result<(StaticDistributionJobRequest, Vec<u8>), ModuleStaticDistributionExecutorError>
    {
        let request = StaticDistributionJobRequest {
            contract: "rustok.static_distribution.job".to_string(),
            distribution_build_id: work_item.build.distribution_build_id,
            claim_id: work_item.claim_id,
            attempt_number: work_item.attempt_number,
            composition_revision: work_item.build.composition_revision,
            composition_digest: work_item.build.composition_digest.clone(),
            generated_output_digest: generated.manifest.output_digest.clone(),
            runner_digest: self.launcher_digest.clone(),
            job_config_digest: self.job_config_digest.clone(),
            toolchain_digest: self.toolchain_digest.clone(),
            build_target: self.build_target.clone(),
            work_item: work_item.clone(),
        };
        let request_bytes = serde_json::to_vec_pretty(&request).map_err(transport_error)?;
        if request_bytes.len() as u64 > MAX_JOB_INPUT_BYTES {
            return Err(ModuleStaticDistributionExecutorError::Rejected(
                "static distribution job request exceeds the input bound".to_string(),
            ));
        }
        Ok((request, request_bytes))
    }
}

struct JobInputPaths {
    request_path: PathBuf,
    generated_manifest_path: PathBuf,
    cargo_dependencies_path: PathBuf,
    registry_source_path: PathBuf,
    receipt_path: PathBuf,
}

fn prepare_job_inputs(
    job_dir: &Path,
    request_bytes: &[u8],
    generated: &rustok_distribution::GeneratedStaticDistributionFiles,
) -> Result<JobInputPaths, ModuleStaticDistributionExecutorError> {
    let paths = JobInputPaths {
        request_path: job_dir.join(JOB_REQUEST_FILE),
        generated_manifest_path: job_dir.join(GENERATED_MANIFEST_FILE),
        cargo_dependencies_path: job_dir.join(CARGO_DEPENDENCIES_FILE),
        registry_source_path: job_dir.join(REGISTRY_SOURCE_FILE),
        receipt_path: job_dir.join(JOB_RECEIPT_FILE),
    };
    write_new_or_verify(&paths.request_path, request_bytes, MAX_JOB_INPUT_BYTES)
        .map_err(ModuleStaticDistributionExecutorError::Transport)?;
    write_new_or_verify(
        &paths.generated_manifest_path,
        &generated.manifest_json,
        MAX_JOB_INPUT_BYTES,
    )
    .map_err(ModuleStaticDistributionExecutorError::Transport)?;
    write_new_or_verify(
        &paths.cargo_dependencies_path,
        generated.cargo_dependencies_toml.as_bytes(),
        MAX_JOB_INPUT_BYTES,
    )
    .map_err(ModuleStaticDistributionExecutorError::Transport)?;
    write_new_or_verify(
        &paths.registry_source_path,
        generated.registry_source.as_bytes(),
        MAX_JOB_INPUT_BYTES,
    )
    .map_err(ModuleStaticDistributionExecutorError::Transport)?;
    Ok(paths)
}

fn build_launcher_command(
    launcher_path: &Path,
    job_config_path: &Path,
    job_dir: &Path,
    paths: &JobInputPaths,
) -> Command {
    let mut command = Command::new(launcher_path);
    command
        .arg("--job-request")
        .arg(&paths.request_path)
        .arg("--generated-manifest")
        .arg(&paths.generated_manifest_path)
        .arg("--cargo-dependencies")
        .arg(&paths.cargo_dependencies_path)
        .arg("--registry-source")
        .arg(&paths.registry_source_path)
        .arg("--job-config")
        .arg(job_config_path)
        .arg("--receipt")
        .arg(&paths.receipt_path)
        .current_dir(job_dir)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

async fn run_launcher_command(
    launcher_path: &Path,
    job_config_path: &Path,
    job_dir: &Path,
    paths: &JobInputPaths,
    execution_timeout: Duration,
) -> Result<(), ModuleStaticDistributionExecutorError> {
    let mut command = build_launcher_command(launcher_path, job_config_path, job_dir, paths);
    match run_fixed_command(&mut command, execution_timeout)
        .await
        .map_err(ModuleStaticDistributionExecutorError::Transport)?
    {
        FixedCommandOutcome::Succeeded => Ok(()),
        FixedCommandOutcome::Failed(status) => {
            Err(ModuleStaticDistributionExecutorError::Transport(format!(
                "static distribution job launcher exited with status {status}"
            )))
        }
        FixedCommandOutcome::TimedOut => Err(ModuleStaticDistributionExecutorError::Transport(
            "static distribution job launcher timed out".into(),
        )),
    }
}

/// A receipt written by a live or forcibly stopped launcher is not yet a
/// completion fact. Admission is create-only even across worker processes;
/// replay requires the worker-observed clean exit bound to the exact bytes.
struct AttemptLaunch {
    started: PathBuf,
    settled: PathBuf,
}

impl AttemptLaunch {
    fn new(job_dir: &Path) -> Self {
        Self {
            started: job_dir.join(LAUNCH_STARTED_FILE),
            settled: job_dir.join(LAUNCH_SETTLED_FILE),
        }
    }

    fn replay_digest(&self, request_digest: &str) -> Result<Option<String>, String> {
        if !path_entry_exists(&self.settled)? {
            return Ok(None);
        }
        if read_bounded_regular(&self.started, DIGEST_BYTES)? != request_digest.as_bytes() {
            return Err("settled launcher does not match the attempt request".into());
        }
        let digest = String::from_utf8(read_bounded_regular(&self.settled, DIGEST_BYTES)?)
            .map_err(|error| error.to_string())?;
        if !valid_digest(&digest) {
            return Err("launcher settlement digest is invalid".into());
        }
        Ok(Some(digest))
    }

    fn begin(&self, receipt: &Path, request_digest: &str) -> Result<(), String> {
        if path_entry_exists(receipt)? {
            return Err("job receipt has no observed launcher settlement".into());
        }
        write_attempt_marker(&self.started, request_digest.as_bytes())
            .map_err(|error| format!("launcher attempt cannot be started or replayed: {error}"))
    }

    fn record_settlement(&self, receipt_digest: &str) -> Result<(), String> {
        write_attempt_marker(&self.settled, receipt_digest.as_bytes())
            .map_err(|error| error.to_string())
    }
}

fn validate_config_inputs(
    launcher_path: &Path,
    launcher_digest: &str,
    job_config_path: &Path,
    job_config_digest: &str,
    work_root: &Path,
    toolchain_digest: &str,
    build_target: &str,
    execution_timeout: Duration,
) -> Result<(), String> {
    if !launcher_path.is_absolute()
        || !job_config_path.is_absolute()
        || !work_root.is_absolute()
        || !valid_digest(launcher_digest)
        || !valid_digest(job_config_digest)
        || !valid_digest(toolchain_digest)
        || !valid_text(build_target, 128)
        || execution_timeout.is_zero()
    {
        return Err("static distribution worker configuration is invalid".to_string());
    }
    Ok(())
}

struct ActiveJobGuard {
    active_jobs: Arc<Mutex<HashSet<PathBuf>>>,
    job_dir: PathBuf,
}

impl ActiveJobGuard {
    fn acquire(
        active_jobs: Arc<Mutex<HashSet<PathBuf>>>,
        job_dir: PathBuf,
    ) -> Result<Self, String> {
        let mut active = active_jobs
            .lock()
            .map_err(|_| "static distribution active-job state is unavailable".to_string())?;
        if !active.insert(job_dir.clone()) {
            return Err("static distribution job attempt is already running".to_string());
        }
        drop(active);
        Ok(Self {
            active_jobs,
            job_dir,
        })
    }
}

impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active_jobs.lock() {
            active.remove(&self.job_dir);
        }
    }
}

#[async_trait]
impl ModuleStaticDistributionExecutor for StaticDistributionWorker {
    async fn execute(
        &self,
        work_item: ModuleStaticDistributionWorkItem,
    ) -> Result<ModuleStaticDistributionCompletionOutcome, ModuleStaticDistributionExecutorError>
    {
        self.execute_inner(work_item).await
    }
}

impl ModuleStaticDistributionExecutorReadiness for StaticDistributionWorker {
    fn is_ready(&self) -> bool {
        self.validate_runtime().is_ok()
    }
}

fn load_and_validate_receipt(
    path: &Path,
    request: &StaticDistributionJobRequest,
    request_digest: &str,
    manifest: &GeneratedStaticDistributionManifest,
) -> Result<
    (ModuleStaticDistributionCompletionOutcome, String),
    ModuleStaticDistributionExecutorError,
> {
    let bytes = read_bounded_regular(path, MAX_JOB_RECEIPT_BYTES)
        .map_err(ModuleStaticDistributionExecutorError::Transport)?;
    let receipt: StaticDistributionJobReceipt =
        serde_json::from_slice(&bytes).map_err(transport_error)?;
    if receipt.contract != "rustok.static_distribution.job_receipt"
        || receipt.distribution_build_id != request.distribution_build_id
        || receipt.claim_id != request.claim_id
        || receipt.attempt_number != request.attempt_number
        || receipt.composition_revision != request.composition_revision
        || receipt.composition_digest != request.composition_digest
        || receipt.generated_output_digest != manifest.output_digest
        || receipt.generated_output_digest != request.generated_output_digest
        || receipt.job_request_digest != request_digest
        || receipt.runner_digest != request.runner_digest
        || receipt.job_config_digest != request.job_config_digest
        || receipt.toolchain_digest != request.toolchain_digest
        || receipt.build_target != request.build_target
        || validate_outcome(&receipt.outcome).is_err()
    {
        return Err(ModuleStaticDistributionExecutorError::Transport(
            "static distribution job receipt does not match the immutable request".to_string(),
        ));
    }
    Ok((receipt.outcome, digest_bytes(&bytes)))
}

fn validate_outcome(outcome: &ModuleStaticDistributionCompletionOutcome) -> Result<(), ()> {
    match outcome {
        ModuleStaticDistributionCompletionOutcome::Succeeded { evidence } => {
            validate_evidence(evidence)
        }
        ModuleStaticDistributionCompletionOutcome::Failed {
            failure_code,
            failure_detail,
        }
        | ModuleStaticDistributionCompletionOutcome::Cancelled {
            failure_code,
            failure_detail,
        } => {
            if valid_text(failure_code, MAX_FAILURE_CODE_BYTES)
                && valid_text(failure_detail, MAX_FAILURE_DETAIL_BYTES)
            {
                Ok(())
            } else {
                Err(())
            }
        }
    }
}

pub(crate) fn validate_evidence(
    evidence: &ModuleStaticDistributionBuildEvidence,
) -> Result<(), ()> {
    evidence.validate().map_err(|_| ())?;
    for (reference, digest) in [
        (&evidence.bundle_reference, &evidence.bundle_root_digest),
        (&evidence.sbom_reference, &evidence.sbom_digest),
        (&evidence.provenance_reference, &evidence.provenance_digest),
        (&evidence.signature_reference, &evidence.signature_digest),
        (
            &evidence.test_evidence_reference,
            &evidence.test_evidence_digest,
        ),
    ] {
        if !valid_text(reference, MAX_REFERENCE_BYTES) || !valid_digest(digest) {
            return Err(());
        }
    }
    Ok(())
}

fn prepare_job_directory(root: &Path, job_dir: &Path) -> Result<(), String> {
    validate_directory(root, "work root")?;
    if job_dir.parent() != Some(root) {
        return Err("static distribution job directory escaped its work root".to_string());
    }
    match fs::create_dir(job_dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            validate_directory(job_dir, "job directory")
        }
        Err(error) => Err(format!(
            "static distribution job directory could not be created: {error}"
        )),
    }
}

fn write_new_or_verify(path: &Path, bytes: &[u8], max_bytes: u64) -> Result<(), String> {
    if bytes.len() as u64 > max_bytes {
        return Err("static distribution job input exceeds its byte bound".to_string());
    }
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => {
            file.write_all(bytes).map_err(|error| {
                format!("static distribution job input could not be written: {error}")
            })?;
            file.sync_all().map_err(|error| {
                format!("static distribution job input could not be synced: {error}")
            })
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let existing = read_bounded_regular(path, max_bytes)?;
            if existing == bytes {
                Ok(())
            } else {
                Err("static distribution job input conflicts with an existing attempt".to_string())
            }
        }
        Err(error) => Err(format!(
            "static distribution job input could not be created: {error}"
        )),
    }
}

fn read_bounded_regular(path: &Path, max_bytes: u64) -> Result<Vec<u8>, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("static distribution job file could not be inspected: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() || metadata.len() > max_bytes {
        return Err("static distribution job file is not a bounded regular file".to_string());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| {
            file.take(max_bytes.saturating_add(1))
                .read_to_end(&mut bytes)
        })
        .map_err(|error| format!("static distribution job file could not be read: {error}"))?;
    if bytes.len() as u64 > max_bytes {
        return Err("static distribution job file exceeds its byte bound".into());
    }
    Ok(bytes)
}

fn path_entry_exists(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!(
            "static distribution job path could not be inspected: {error}"
        )),
    }
}

fn required_instance_path(
    layout: &rustok_runtime::InstanceLayout,
    name: &str,
) -> Result<PathBuf, String> {
    let path =
        PathBuf::from(std::env::var(name).map_err(|_| format!("{name} must be configured"))?);
    if path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(format!(
            "{name} must be a path relative to RUSTOK_INSTANCE_ROOT"
        ));
    }
    layout
        .resolve_relative(path)
        .map_err(|error| error.to_string())
}

fn required_digest(name: &str) -> Result<String, String> {
    let value = std::env::var(name).map_err(|_| format!("{name} must be configured"))?;
    if valid_digest(&value) {
        Ok(value)
    } else {
        Err(format!("{name} must be a lowercase sha256 digest"))
    }
}

fn required_text(name: &str, max_bytes: usize) -> Result<String, String> {
    let value = std::env::var(name).map_err(|_| format!("{name} must be configured"))?;
    if valid_text(&value, max_bytes) {
        Ok(value)
    } else {
        Err(format!("{name} is invalid"))
    }
}

fn validate_regular_file(path: &Path, label: &str) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("static distribution {label} could not be inspected: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!(
            "static distribution {label} must be a non-symlink file"
        ));
    }
    Ok(())
}

fn validate_directory(path: &Path, label: &str) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("static distribution {label} could not be inspected: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(format!(
            "static distribution {label} must be a non-symlink directory"
        ));
    }
    Ok(())
}

fn canonical_path(path: &Path, label: &str) -> Result<PathBuf, String> {
    fs::canonicalize(path)
        .map_err(|error| format!("static distribution {label} could not be resolved: {error}"))
}

fn verify_file_digest(path: &Path, expected: &str, label: &str) -> Result<(), String> {
    let mut file = fs::File::open(path)
        .map_err(|error| format!("static distribution {label} could not be opened: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("static distribution {label} could not be hashed: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual = format!("sha256:{}", hex::encode(hasher.finalize()));
    if actual == expected {
        Ok(())
    } else {
        Err(format!("static distribution {label} digest mismatch"))
    }
}

fn digest_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn valid_digest(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn valid_text(value: &str, max_bytes: usize) -> bool {
    !value.trim().is_empty()
        && value.trim() == value
        && value.len() <= max_bytes
        && !value.chars().any(char::is_control)
}

fn transport_error(error: impl std::fmt::Display) -> ModuleStaticDistributionExecutorError {
    ModuleStaticDistributionExecutorError::Transport(error.to_string())
}

#[cfg(all(test, target_os = "linux"))]
mod attempt_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    struct Fixture {
        dir: tempfile::TempDir,
        worker: StaticDistributionWorker,
        request: StaticDistributionJobRequest,
        request_digest: String,
        generated: GeneratedStaticDistributionManifest,
        paths: JobInputPaths,
        outcome: ModuleStaticDistributionCompletionOutcome,
    }

    impl Fixture {
        fn new(script: &str, timeout: Duration) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path();
            let launcher = path.join("launcher");
            fs::write(&launcher, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&launcher, fs::Permissions::from_mode(0o700)).unwrap();
            let item = crate::contract_tests::sample_work_item(digest_bytes(b"platform"));
            let worker = StaticDistributionWorker::new_for_test(
                launcher,
                digest_bytes(script.as_bytes()),
                path.join("job-config.json"),
                digest_bytes(b"config"),
                path.to_owned(),
                item.build.toolchain_digest.clone(),
                item.build.build_target.clone(),
                timeout,
            );
            let generated = generate_static_distribution(&item).unwrap();
            let (request, request_bytes) = worker.build_job_request(&item, &generated).unwrap();
            let request_digest = digest_bytes(&request_bytes);
            let paths = prepare_job_inputs(path, &request_bytes, &generated).unwrap();
            let outcome = ModuleStaticDistributionCompletionOutcome::Failed {
                failure_code: "fixture".into(),
                failure_detail: "fixture failure".into(),
            };
            crate::job::write_terminal_receipt(
                &path.join("fixture-receipt"),
                &request,
                &request_digest,
                outcome.clone(),
            )
            .unwrap();
            Self {
                dir,
                worker,
                request,
                request_digest,
                generated: generated.manifest,
                paths,
                outcome,
            }
        }

        async fn run(
            &self,
        ) -> Result<ModuleStaticDistributionCompletionOutcome, ModuleStaticDistributionExecutorError>
        {
            self.worker
                .execute_attempt(
                    self.dir.path(),
                    &self.paths,
                    &self.request,
                    &self.request_digest,
                    &self.generated,
                )
                .await
        }
    }

    #[tokio::test]
    async fn exact_receipt_replay_requires_observed_exit_and_unchanged_bytes() {
        let fixture = Fixture::new(
            "/bin/cp fixture-receipt job-receipt.json; echo run >> runs",
            Duration::from_secs(5),
        );
        assert_eq!(fixture.run().await.unwrap(), fixture.outcome);
        assert_eq!(fixture.run().await.unwrap(), fixture.outcome);
        assert_eq!(fs::read(fixture.dir.path().join("runs")).unwrap(), b"run\n");
        let mut receipt = fs::read(&fixture.paths.receipt_path).unwrap();
        receipt.push(b'\n'); // valid JSON with different exact bytes
        fs::write(&fixture.paths.receipt_path, receipt).unwrap();
        assert!(fixture.run().await.is_err());
    }

    #[tokio::test]
    async fn written_receipt_without_clean_exit_cannot_confirm_or_relaunch() {
        for script in [
            "/bin/cp fixture-receipt job-receipt.json; exit 7",
            "/bin/cp fixture-receipt job-receipt.json; sleep 10",
            "/bin/cp fixture-receipt job-receipt.json; sleep 10 & exit 0",
        ] {
            let fixture = Fixture::new(script, Duration::from_secs(2));
            assert!(fixture.run().await.is_err());
            assert!(fixture.paths.receipt_path.exists());
            assert!(fixture.dir.path().join(LAUNCH_STARTED_FILE).exists());
            assert!(!fixture.dir.path().join(LAUNCH_SETTLED_FILE).exists());
            assert!(fixture.run().await.is_err());
        }
    }

    #[tokio::test]
    async fn preexisting_receipt_without_admission_is_not_reused() {
        let fixture = Fixture::new("touch started; exit 0", Duration::from_secs(5));
        fs::copy(
            fixture.dir.path().join("fixture-receipt"),
            &fixture.paths.receipt_path,
        )
        .unwrap();
        assert!(fixture.run().await.is_err());
        assert!(!fixture.dir.path().join("started").exists());
        assert!(!fixture.dir.path().join(LAUNCH_STARTED_FILE).exists());
        assert!(!fixture.dir.path().join(LAUNCH_SETTLED_FILE).exists());
    }

    #[tokio::test]
    async fn cancellation_and_duplicate_launch_keep_the_attempt_quarantined() {
        let fixture = Fixture::new(
            "/bin/cp fixture-receipt job-receipt.json; sleep 2; touch late",
            Duration::from_secs(5),
        );
        let mut run = Box::pin(fixture.run());
        tokio::select! {
            result = &mut run => panic!("fixture did not stay running: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(3), async {
                while !fixture.paths.receipt_path.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }) => result.unwrap(),
        }
        assert!(fixture.run().await.is_err());
        drop(run);
        assert!(fixture.run().await.is_err());
        tokio::time::sleep(Duration::from_millis(2200)).await;
        assert!(!fixture.dir.path().join("late").exists());
        assert!(!fixture.dir.path().join(LAUNCH_SETTLED_FILE).exists());
    }

    #[test]
    fn create_only_admission_refuses_duplicate_even_before_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let first = AttemptLaunch::new(dir.path());
        let second = AttemptLaunch::new(dir.path());
        let receipt = dir.path().join(JOB_RECEIPT_FILE);
        let digest = digest_bytes(b"request");
        first.begin(&receipt, &digest).unwrap();
        assert!(second.begin(&receipt, &digest).is_err());
        assert_eq!(second.replay_digest(&digest).unwrap(), None);
        assert!(
            write_attempt_marker(&dir.path().join("job-execution-started"), digest.as_bytes())
                .is_ok()
        );
        assert!(
            write_attempt_marker(&dir.path().join("job-execution-started"), digest.as_bytes())
                .is_err()
        );
    }
}
