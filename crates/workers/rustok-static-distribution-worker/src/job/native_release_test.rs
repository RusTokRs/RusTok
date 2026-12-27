//! Execute only the reviewed, closed native release checks. The original
//! server artifact is independently re-hashed around testing; the libtest
//! transcript proves code-contract cases, not live service readiness.
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

use rustok_build::BuildExecutionPlan;
use rustok_modules::{
    MAX_NATIVE_RELEASE_TEST_TRANSCRIPT_BYTES, NativeCandidateWork, NativeReleaseTestEvidence,
    NativeServerBuildEvidenceReference, NativeServerBuildIdentity, NativeServerInventory,
    OciArtifactReference, native_release_test_cargo_args, native_release_test_cases,
    validate_native_release_test_transcript,
};
use rustok_runtime::{NATIVE_STARTUP_PROBE_COMMAND, NativeStartupProbeResponse};

use super::{
    MAX_CARGO_LOCK_BYTES, NativeCandidateServerArtifact, PreparedNativeCandidateWorkspace,
    StaticDistributionJobConfig, StaticDistributionJobError, WORKSPACE_LOCK_FILE,
    digest_bounded_regular, digest_file, io_error,
    native_server::{validate_release_plan, verify_admin_assets},
    pipeline::run_fixed_cargo_with_stdout,
    validate_directory, write_attempt_marker,
};
use crate::fixed_process::{FixedCommandOutcome, run_fixed_command_with_stdout};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_STARTUP_BYTES: u64 = 4096;

/// Only the fixed runner constructs this observation. It is not a transport
/// input or a caller-provided success flag.
#[derive(Clone, Debug)]
pub struct NativeReleaseTestObservation {
    identity: NativeServerBuildIdentity,
    executable_digest: String,
    plan: BuildExecutionPlan,
    startup_nonce: uuid::Uuid,
    startup_probe: NativeStartupProbeResponse,
    transcript: String,
}

impl NativeReleaseTestObservation {
    pub(crate) fn evidence(
        &self,
        inventory: NativeServerInventory,
        server: OciArtifactReference,
        signature: OciArtifactReference,
        build: NativeServerBuildEvidenceReference,
    ) -> Result<NativeReleaseTestEvidence, StaticDistributionJobError> {
        inventory.validate().map_err(|e| invalid(&e.to_string()))?;
        if inventory.identity != self.identity
            || inventory.files[0].digest != self.executable_digest
        {
            return Err(invalid(
                "native release test observation does not match the signed server",
            ));
        }
        NativeReleaseTestEvidence::new(
            server,
            signature,
            build,
            inventory,
            &self.plan,
            self.startup_nonce,
            self.startup_probe.clone(),
            self.transcript.clone(),
        )
        .map_err(|e| invalid(&e.to_string()))
    }

    pub(crate) fn matches_candidate(&self, candidate: &NativeCandidateServerArtifact) -> bool {
        self.identity == candidate.inventory_identity()
            && self.executable_digest == candidate.digest()
    }
}

fn invalid(message: &str) -> StaticDistributionJobError {
    StaticDistributionJobError::InvalidInput(message.to_owned())
}

/// Exercise the exact compiled executable and selected role-contract library
/// cases before any signing. A different target host, failed/zero-match
/// libtest, or modified build/asset input must stop publication.
pub async fn qualify_native_release_tests(
    prepared: &PreparedNativeCandidateWorkspace,
    work: &NativeCandidateWork,
    candidate: &NativeCandidateServerArtifact,
    config: &StaticDistributionJobConfig,
) -> Result<NativeReleaseTestObservation, StaticDistributionJobError> {
    let descriptor = work
        .descriptor()
        .map_err(|error| invalid(&error.to_string()))?;
    qualify_native_release_descriptor_tests(prepared, &descriptor, candidate, config).await
}

pub async fn qualify_native_release_descriptor_tests(
    prepared: &PreparedNativeCandidateWorkspace,
    work: &rustok_modules::NativeCandidateWorkDescriptor,
    candidate: &NativeCandidateServerArtifact,
    config: &StaticDistributionJobConfig,
) -> Result<NativeReleaseTestObservation, StaticDistributionJobError> {
    config.validate_runtime()?;
    work.validate()
        .map_err(|error| invalid(&error.to_string()))?;
    let plan = &work.execution_plan;
    let manifest = work.manifest_toml.as_bytes();
    let identity = candidate.inventory_identity();
    if identity.binding != prepared.binding
        || &identity.binding != &work.binding
        || identity.overlay_digest != work.overlay_digest
        || identity.lease_id != work.lease.lease_id
        || identity.worker_id != work.lease.worker_id
        || identity.source_lock_digest != prepared.source_lock_digest
        || identity.target != config.build_target
        || identity.toolchain_digest != config.toolchain_digest
        || identity.publisher_config_digest != config.publisher_config_digest
    {
        return Err(invalid(
            "native release tests require the exact compiled lease and plan",
        ));
    }
    validate_release_plan(
        &prepared.files,
        plan,
        manifest,
        &prepared.source_lock_digest,
        config,
    )?;
    verify_admin_assets(
        prepared.workspace(),
        plan,
        identity.admin_assets_digest.as_deref(),
    )?;
    let execution_dir = prepared
        .workspace()
        .parent()
        .ok_or_else(|| invalid("native workspace has no attempt directory"))?
        .join("native-server-execution");
    validate_directory(&execution_dir, "native release test execution")?;
    let (startup_nonce, startup_probe, transcript) = run_checks(
        prepared.workspace(),
        prepared.manifest_path(),
        &execution_dir,
        plan,
        config,
        candidate.binary(),
        candidate.digest(),
        &prepared.source_lock_digest,
    )
    .await?;
    validate_release_plan(
        &prepared.files,
        plan,
        manifest,
        &prepared.source_lock_digest,
        config,
    )?;
    verify_admin_assets(
        prepared.workspace(),
        plan,
        identity.admin_assets_digest.as_deref(),
    )?;
    Ok(NativeReleaseTestObservation {
        identity,
        executable_digest: candidate.digest().to_owned(),
        plan: plan.clone(),
        startup_nonce,
        startup_probe,
        transcript,
    })
}

pub(super) async fn run_checks(
    workspace: &Path,
    manifest: &Path,
    execution_dir: &Path,
    plan: &BuildExecutionPlan,
    config: &StaticDistributionJobConfig,
    binary: &Path,
    executable_digest: &str,
    lock_digest: &str,
) -> Result<(uuid::Uuid, NativeStartupProbeResponse, String), StaticDistributionJobError> {
    let args = native_release_test_cargo_args(plan).map_err(|e| invalid(&e.to_string()))?;
    let expected = native_release_test_cases(plan).map_err(|e| invalid(&e.to_string()))?;
    verify_inputs(workspace, binary, executable_digest, lock_digest).await?;
    // A failed or cancelled attempt cannot silently adopt its test output.
    write_attempt_marker(
        &execution_dir.join("native-release-test-attempt.json"),
        b"{}",
    )?;
    let nonce = uuid::Uuid::new_v4();
    let mut command = Command::new(binary);
    command
        .arg(NATIVE_STARTUP_PROBE_COMMAND)
        .arg(nonce.to_string())
        .current_dir(execution_dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", execution_dir.join("home"))
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let (outcome, stdout) =
        run_fixed_command_with_stdout(&mut command, STARTUP_TIMEOUT, MAX_STARTUP_BYTES)
            .await
            .map_err(StaticDistributionJobError::Command)?;
    if !matches!(outcome, FixedCommandOutcome::Succeeded) {
        return Err(invalid(
            "native compiled executable did not pass the offline startup probe",
        ));
    }
    let probe: NativeStartupProbeResponse = serde_json::from_slice(&stdout)
        .map_err(|_| invalid("invalid offline startup probe response"))?;
    if !probe.matches_challenge(nonce) {
        return Err(invalid("offline startup probe challenge mismatch"));
    }
    let (outcome, stdout) = run_fixed_cargo_with_stdout(
        &args,
        workspace,
        config,
        execution_dir,
        manifest,
        MAX_NATIVE_RELEASE_TEST_TRANSCRIPT_BYTES,
    )
    .await?;
    // Preserve bounded failure diagnostics privately, too. A failed or
    // malformed transcript never reaches publisher evidence.
    write_attempt_marker(
        &execution_dir.join("native-release-test-transcript.txt"),
        &stdout,
    )?;
    if !matches!(outcome, FixedCommandOutcome::Succeeded) {
        return Err(StaticDistributionJobError::Command(
            "selected native release tests failed or timed out".into(),
        ));
    }
    let transcript = String::from_utf8(stdout)
        .map_err(|_| invalid("native release test output is not UTF-8"))?;
    validate_native_release_test_transcript(&expected, &transcript)
        .map_err(|_| invalid("exact native release test results were not observed"))?;
    verify_inputs(workspace, binary, executable_digest, lock_digest).await?;
    Ok((nonce, probe, transcript))
}

async fn verify_inputs(
    workspace: &Path,
    binary: &Path,
    executable: &str,
    lock: &str,
) -> Result<(), StaticDistributionJobError> {
    let binary = binary.to_owned();
    let lock_path = workspace.join(WORKSPACE_LOCK_FILE);
    let executable = executable.to_owned();
    let lock = lock.to_owned();
    tokio::task::spawn_blocking(move || {
        let metadata = fs::symlink_metadata(&binary).map_err(io_error)?;
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || metadata.len() == 0
            || metadata.len() > rustok_runtime::MAX_DEPLOYMENT_ARTIFACT_BYTES
            || digest_file(&binary)? != executable
            || digest_bounded_regular(&lock_path, MAX_CARGO_LOCK_BYTES)? != lock
        {
            return Err(invalid("native release test input digest changed"));
        }
        Ok(())
    })
    .await
    .map_err(|_| invalid("native release test input verification did not settle"))?
}
