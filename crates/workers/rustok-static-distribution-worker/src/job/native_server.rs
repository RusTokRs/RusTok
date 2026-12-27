use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use crate::fixed_process::FixedCommandOutcome;
use rustok_build::{BuildExecutionPlan, NativeCandidateOverlayBinding};
use rustok_modules::NativeCandidateWork;

use super::{
    MAX_CARGO_LOCK_BYTES, NativeAdminToolchain, NativeIggyBrokerInput,
    PreparedNativeCandidateWorkspace, StaticDistributionJobConfig, StaticDistributionJobError,
    WORKSPACE_LOCK_FILE, digest_bounded_regular, digest_bytes, digest_file, io_error,
    native_admin::{
        admin_assets_digest, build_admin_assets, requires_embedded_admin, validate_admin_plan,
    },
    native_build_evidence::{MAX_CARGO_TRANSCRIPT_BYTES, NativeBuildObservation, observe_build},
    pipeline::run_fixed_cargo_with_stdout,
    validate_directory,
    workspace::{NativeCandidateFiles, validate_native_workspace_plan},
};

const IGGY_CONNECTOR_SLUG: &str = "iggy_connector";
const IGGY_BROKER_FILENAME: &str = "iggy-server";
const MAX_IGGY_BROKER_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug)]
pub struct NativeIggyBrokerArtifact {
    binary: PathBuf,
    digest: String,
}

impl NativeIggyBrokerArtifact {
    pub fn binary(&self) -> &Path {
        &self.binary
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }
}

/// Output of the unpublished native server build stage. This is neither test
/// evidence nor a role bundle and must not be passed to the promotion publisher.
#[derive(Debug)]
pub struct NativeCandidateServerArtifact {
    binary: PathBuf,
    digest: String,
    observation: NativeBuildObservation,
    admin_assets_digest: Option<String>,
    iggy_broker: Option<NativeIggyBrokerArtifact>,
    lock_digest: String,
    binding: NativeCandidateOverlayBinding,
    lease_id: uuid::Uuid,
    worker_id: uuid::Uuid,
    overlay_digest: String,
    toolchain_digest: String,
    publisher_config_digest: String,
    target: String,
}

impl NativeCandidateServerArtifact {
    pub fn binary(&self) -> &Path {
        &self.binary
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub(crate) fn observation(&self) -> &NativeBuildObservation {
        &self.observation
    }
    pub fn admin_assets_digest(&self) -> Option<&str> {
        self.admin_assets_digest.as_deref()
    }
    pub fn iggy_broker(&self) -> Option<&NativeIggyBrokerArtifact> {
        self.iggy_broker.as_ref()
    }
    pub fn lock_digest(&self) -> &str {
        &self.lock_digest
    }
    pub fn binding(&self) -> &NativeCandidateOverlayBinding {
        &self.binding
    }
    pub fn lease_id(&self) -> uuid::Uuid {
        self.lease_id
    }
    pub(crate) fn inventory_identity(&self) -> rustok_modules::NativeServerBuildIdentity {
        rustok_modules::NativeServerBuildIdentity {
            binding: self.binding.clone(),
            overlay_digest: self.overlay_digest.clone(),
            lease_id: self.lease_id,
            worker_id: self.worker_id,
            source_lock_digest: self.lock_digest.clone(),
            toolchain_digest: self.toolchain_digest.clone(),
            publisher_config_digest: self.publisher_config_digest.clone(),
            target: self.target.clone(),
            admin_assets_digest: self.admin_assets_digest.clone(),
        }
    }
    pub fn toolchain_digest(&self) -> &str {
        &self.toolchain_digest
    }
    pub(crate) fn publisher_config_digest(&self) -> &str {
        &self.publisher_config_digest
    }
    pub fn target(&self) -> &str {
        &self.target
    }
}

/// Build embedded Admin (when required) and the claimed Linux server in one
/// unpublished attempt. A pre-existing dist is never accepted in place of the
/// offline build. This does not renew the lease, sign, publish, or roll out.
pub async fn compile_native_candidate_server(
    prepared: &PreparedNativeCandidateWorkspace,
    work: &NativeCandidateWork,
    config: &StaticDistributionJobConfig,
    admin_tools: Option<&NativeAdminToolchain>,
) -> Result<NativeCandidateServerArtifact, StaticDistributionJobError> {
    let descriptor = work
        .descriptor()
        .map_err(|error| invalid(&error.to_string()))?;
    compile_native_candidate_descriptor(prepared, &descriptor, config, admin_tools).await
}

/// Compile only the exact authenticated owner descriptor, still revalidating
/// the materialized inputs and fixed toolchain before any execution.
pub async fn compile_native_candidate_descriptor(
    prepared: &PreparedNativeCandidateWorkspace,
    work: &rustok_modules::NativeCandidateWorkDescriptor,
    config: &StaticDistributionJobConfig,
    admin_tools: Option<&NativeAdminToolchain>,
) -> Result<NativeCandidateServerArtifact, StaticDistributionJobError> {
    work.validate()
        .map_err(|error| invalid(&error.to_string()))?;
    let source = &work.binding;
    if source != &prepared.binding || work.lease.build_id != prepared.binding.build_id {
        return Err(invalid(
            "native server stage requires the claim for the prepared candidate",
        ));
    }
    let plan = &work.execution_plan;
    let manifest = work.manifest_toml.as_bytes();
    config.validate_runtime()?;
    let publisher = crate::publisher::StaticDistributionPublisherConfig::load(
        &config.publisher_config_path,
        &config.publisher_config_digest,
    )
    .map_err(|error| StaticDistributionJobError::InvalidConfig(error.to_string()))?;
    publisher
        .validate_native_signing_mode()
        .map_err(|error| StaticDistributionJobError::InvalidConfig(error.to_string()))?;
    validate_release_plan(
        &prepared.files,
        plan,
        manifest,
        &prepared.source_lock_digest,
        config,
    )?;
    let broker_input = native_iggy_broker_input(manifest, config)?;
    let artifact_limit = publisher.max_artifact_bytes.min(MAX_IGGY_BROKER_BYTES);
    // Reject missing or untrusted input before starting the costly server build.
    if let Some(input) = broker_input {
        read_native_iggy_broker(input, artifact_limit)?;
    }
    let admin_assets_digest = if requires_embedded_admin(plan) {
        validate_admin_plan(manifest, plan)?;
        let tools = admin_tools
            .ok_or_else(|| invalid("embedded Admin requires a pinned offline toolchain"))?;
        Some(build_admin_assets(&prepared.files, config, tools).await?)
    } else {
        None
    };
    let (binary, digest, observation) = compile_server(
        &prepared.files,
        plan,
        manifest,
        &prepared.source_lock_digest,
        config,
        publisher.max_artifact_bytes,
        admin_assets_digest.as_deref(),
    )
    .await?;
    let iggy_broker = broker_input
        .map(|input| stage_native_iggy_broker(input, &binary, artifact_limit))
        .transpose()?;
    Ok(NativeCandidateServerArtifact {
        binary,
        digest,
        observation,
        admin_assets_digest,
        iggy_broker,
        lock_digest: prepared.source_lock_digest.clone(),
        binding: prepared.binding.clone(),
        lease_id: work.lease.lease_id,
        worker_id: work.lease.worker_id,
        overlay_digest: work.overlay_digest.clone(),
        toolchain_digest: config.toolchain_digest.clone(),
        publisher_config_digest: config.publisher_config_digest.clone(),
        target: config.build_target.clone(),
    })
}

fn native_iggy_broker_input<'a>(
    manifest: &[u8],
    config: &'a StaticDistributionJobConfig,
) -> Result<Option<&'a NativeIggyBrokerInput>, StaticDistributionJobError> {
    let manifest =
        std::str::from_utf8(manifest).map_err(|_| invalid("invalid native manifest UTF-8"))?;
    let manifest = rustok_manifest::parse_modules_manifest(manifest)
        .map_err(|_| invalid("invalid native manifest"))?;
    if !manifest.modules.contains_key(IGGY_CONNECTOR_SLUG) {
        return Ok(None);
    }
    // Every Core candidate has the connector. Only explicit artifact input
    // requests shipping a local broker; it never activates a delivery profile.
    let Some(input) = config.native_iggy_broker.as_ref() else {
        return Ok(None);
    };
    if input.target != config.build_target {
        return Err(invalid(
            "native Iggy broker target does not match the release target",
        ));
    }
    Ok(Some(input))
}

fn read_native_iggy_broker(
    input: &NativeIggyBrokerInput,
    max_bytes: u64,
) -> Result<Vec<u8>, StaticDistributionJobError> {
    validate_output_file(&input.executable, max_bytes)?;
    let mut bytes = Vec::new();
    fs::File::open(&input.executable)
        .map_err(io_error)?
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 > max_bytes {
        return Err(invalid(
            "native Iggy broker exceeds the artifact size limit",
        ));
    }
    if digest_bytes(&bytes) != input.digest {
        return Err(invalid(
            "native Iggy broker digest does not match the pinned input",
        ));
    }
    let machine: u16 = match input.target.as_str() {
        "x86_64-unknown-linux-gnu" => 62,
        "aarch64-unknown-linux-gnu" => 183,
        _ => return Err(invalid("bundled Iggy broker target is unsupported")),
    };
    // Require a little-endian ELF64 executable or PIE for the reviewed CPU.
    if !bytes.starts_with(b"\x7fELF\x02\x01\x01")
        || !matches!(bytes.get(16..18), Some([2 | 3, 0]))
        || bytes.get(18..20) != Some(machine.to_le_bytes().as_slice())
    {
        return Err(invalid(
            "native Iggy broker executable does not match the release target",
        ));
    }
    Ok(bytes)
}

fn stage_native_iggy_broker(
    input: &NativeIggyBrokerInput,
    server_binary: &Path,
    max_bytes: u64,
) -> Result<NativeIggyBrokerArtifact, StaticDistributionJobError> {
    #[cfg(not(unix))]
    {
        let _ = (input, server_binary, max_bytes);
        Err(invalid("bundled Iggy release needs a Unix build worker"))
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let bytes = read_native_iggy_broker(input, max_bytes)?;
        let path = server_binary
            .parent()
            .ok_or_else(|| invalid("native server output has no parent directory"))?
            .join(IGGY_BROKER_FILENAME);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(io_error)?;
        file.write_all(&bytes).map_err(io_error)?;
        file.set_permissions(fs::Permissions::from_mode(0o755))
            .map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        if digest_bounded_regular(&path, max_bytes)? != input.digest {
            return Err(invalid("staged Iggy broker digest changed after packaging"));
        }
        Ok(NativeIggyBrokerArtifact {
            binary: path,
            digest: input.digest.clone(),
        })
    }
}

async fn compile_server(
    files: &NativeCandidateFiles,
    plan: &BuildExecutionPlan,
    manifest: &[u8],
    lock_digest: &str,
    config: &StaticDistributionJobConfig,
    max_binary_bytes: u64,
    admin_digest: Option<&str>,
) -> Result<(PathBuf, String, NativeBuildObservation), StaticDistributionJobError> {
    validate_release_plan(files, plan, manifest, lock_digest, config)?;
    verify_admin_assets(&files.workspace, plan, admin_digest)?;

    // Outside the CAS tree so a checked-in target directory cannot supply
    // caches or the final executable. Never adopt an earlier attempt's files.
    let job_dir = files
        .workspace
        .parent()
        .ok_or_else(|| invalid("native workspace has no job directory"))?;
    validate_directory(job_dir, "native candidate job directory")?;
    let execution_dir = job_dir.join("native-server-execution");
    fs::create_dir(&execution_dir).map_err(io_error)?;
    let args = rustok_modules::native_server_build_cargo_args(plan, &config.build_target)
        .map_err(|_| invalid("invalid reviewed Cargo build args"))?;
    let (outcome, transcript) = run_fixed_cargo_with_stdout(
        &args,
        &files.workspace,
        config,
        &execution_dir,
        &files.manifest_path,
        MAX_CARGO_TRANSCRIPT_BYTES,
    )
    .await?;
    match outcome {
        FixedCommandOutcome::Succeeded => {}
        FixedCommandOutcome::Failed(_) => {
            return Err(StaticDistributionJobError::Command(
                "native candidate Cargo build failed".into(),
            ));
        }
        FixedCommandOutcome::TimedOut => {
            return Err(StaticDistributionJobError::Command(
                "native candidate Cargo build timed out".into(),
            ));
        }
    }

    validate_release_plan(files, plan, manifest, lock_digest, config)?;
    verify_admin_assets(&files.workspace, plan, admin_digest)?;
    let target_root = execution_dir.join("target");
    let supported_target = target_root.join(&config.build_target);
    let target_dir = supported_target.join("release");
    for directory in [&execution_dir, &target_root, &supported_target, &target_dir] {
        validate_directory(directory, "native Cargo output directory")?;
    }
    let binary = target_dir.join("rustok-server");
    let metadata = validate_output_file(&binary, max_binary_bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(invalid("native Cargo output is not executable"));
        }
    }
    #[cfg(not(unix))]
    drop(metadata);
    let workspace = files.workspace.clone();
    let features = plan.cargo_features.clone();
    let lock_digest = lock_digest.to_owned();
    // Hashing a large executable, resolving lock identities and fsyncing the
    // bounded transcript must not stall the lease heartbeat.
    tokio::task::spawn_blocking(move || {
        let digest = digest_file(&binary)?;
        let observation = observe_build(
            &workspace,
            &binary,
            &features,
            args,
            &lock_digest,
            &transcript,
        )?;
        // Preserve the original transcript privately for authorized audit,
        // not path-bearing compiler diagnostics in the published evidence.
        super::write_attempt_marker(
            &execution_dir.join("cargo-build-transcript.jsonl"),
            &transcript,
        )?;
        Ok((binary, digest, observation))
    })
    .await
    .map_err(|_| invalid("native build evidence task did not settle"))?
}

fn verify_source_lock(workspace: &Path, expected: &str) -> Result<(), StaticDistributionJobError> {
    if digest_bounded_regular(&workspace.join(WORKSPACE_LOCK_FILE), MAX_CARGO_LOCK_BYTES)?
        != expected
    {
        return Err(invalid(
            "native candidate Cargo.lock does not match reviewed source bytes",
        ));
    }
    Ok(())
}

pub(super) fn validate_release_plan(
    files: &NativeCandidateFiles,
    plan: &BuildExecutionPlan,
    manifest: &[u8],
    lock_digest: &str,
    config: &StaticDistributionJobConfig,
) -> Result<(), StaticDistributionJobError> {
    if plan.cargo_profile != "release" || !config.build_target.contains("-linux-") {
        return Err(invalid(
            "native server stage currently requires a Linux release profile",
        ));
    }
    validate_native_workspace_plan(files, manifest, plan, config)?;
    verify_source_lock(&files.workspace, lock_digest)
}

pub(super) fn verify_admin_assets(
    workspace: &Path,
    plan: &BuildExecutionPlan,
    expected: Option<&str>,
) -> Result<(), StaticDistributionJobError> {
    if requires_embedded_admin(plan) {
        let expected = expected
            .ok_or_else(|| invalid("embedded Admin requires assets built for this attempt"))?;
        if admin_assets_digest(workspace)? != expected {
            return Err(invalid(
                "embedded Admin assets differ from this attempt's build",
            ));
        }
    }
    Ok(())
}

fn validate_output_file(
    path: &Path,
    max_bytes: u64,
) -> Result<fs::Metadata, StaticDistributionJobError> {
    let metadata = fs::symlink_metadata(path).map_err(io_error)?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() == 0
        || metadata.len() > max_bytes
    {
        return Err(invalid(
            "native Cargo or asset output is not a bounded nonempty regular file",
        ));
    }
    Ok(metadata)
}

fn invalid(message: &str) -> StaticDistributionJobError {
    StaticDistributionJobError::InvalidInput(message.to_owned())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use rustok_build::BuildRuntimeMode;
    use std::{os::unix::fs::PermissionsExt, process::Command};

    #[test]
    fn broker_is_staged_only_with_explicit_input_and_keeps_the_reviewed_digest() {
        let mut fixture = Fixture::new(false);
        let with_iggy = br#"
schema = 2
[modules.iggy_connector]
crate = "rustok-iggy-connector"
source = "path"
path = "crates/modules/rustok-iggy-connector"
required = true
"#;
        assert!(
            native_iggy_broker_input(SOURCE_DEFAULT, &fixture.config)
                .unwrap()
                .is_none()
        );
        assert!(
            native_iggy_broker_input(with_iggy, &fixture.config)
                .unwrap()
                .is_none()
        );
        let source = fixture.root.join("verified-iggy");
        let mut bytes = vec![0; 64];
        bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        bytes[16] = 3;
        bytes[18] = 62;
        fs::write(&source, &bytes).unwrap();
        fixture.config.native_iggy_broker = Some(NativeIggyBrokerInput {
            executable: source.clone(),
            digest: digest_bytes(&bytes),
            target: "x86_64-unknown-linux-gnu".into(),
        });
        fixture.config.build_target = "x86_64-unknown-linux-gnu".into();
        assert!(
            native_iggy_broker_input(SOURCE_DEFAULT, &fixture.config)
                .unwrap()
                .is_none()
        );
        let chosen = native_iggy_broker_input(with_iggy, &fixture.config)
            .unwrap()
            .unwrap();
        let server = fixture.root.join("rustok-server");
        let artifact = stage_native_iggy_broker(chosen, &server, 64).unwrap();
        assert_eq!(artifact.binary().file_name().unwrap(), IGGY_BROKER_FILENAME);
        assert_eq!(artifact.digest(), chosen.digest.as_str());
        assert_eq!(fs::read(artifact.binary()).unwrap(), bytes);
        assert_eq!(
            fs::metadata(artifact.binary())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        assert!(stage_native_iggy_broker(chosen, &server, 64).is_err());
        assert!(read_native_iggy_broker(chosen, 63).is_err());
        bytes[63] ^= 1;
        fs::write(&source, bytes).unwrap();
        assert!(read_native_iggy_broker(chosen, 64).is_err());
    }

    const SOURCE_LOCK: &str =
        "version = 4\n\n[[package]]\nname = \"rustok-server\"\nversion = \"0.0.0\"\n";
    const SOURCE_DEFAULT: &[u8] = b"schema = 2\n[modules]\n";
    const SERVER_TOML: &str = r#"
[package]
name = "rustok-server"
version = "0.0.0"
edition = "2024"

[features]
default = ["mod-blog", "mod-forum", "mod-ai", "mod-forms", "mod-tax"]
mod-blog = []
mod-forum = []
mod-ai = []
mod-forms = []
mod-tax = []
embed-admin = []
"#;

    struct Fixture {
        root: PathBuf,
        files: NativeCandidateFiles,
        manifest: Vec<u8>,
        config: StaticDistributionJobConfig,
        plan: BuildExecutionPlan,
    }

    impl Fixture {
        fn new(embed: bool) -> Self {
            let root = std::env::temp_dir().join(format!(
                "rustok-native-server-test-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir(&root).unwrap();
            let mut fixture = Self::populate(root, embed);
            fixture.config.cargo_digest = digest_file(&fixture.config.cargo_path).unwrap();
            fixture.config.rustc_digest = digest_file(&fixture.config.rustc_path).unwrap();
            fixture
        }

        fn populate(root: PathBuf, embed: bool) -> Self {
            let workspace = root.join("native-candidate-workspace");
            fs::create_dir_all(workspace.join("apps/server/src")).unwrap();
            fs::write(
                workspace.join("Cargo.toml"),
                "[workspace]\nmembers = [\"apps/server\"]\nresolver = \"3\"\n",
            )
            .unwrap();
            fs::write(workspace.join("apps/server/Cargo.toml"), SERVER_TOML).unwrap();
            fs::write(workspace.join("Cargo.lock"), SOURCE_LOCK).unwrap();
            fs::write(workspace.join("modules.toml"), SOURCE_DEFAULT).unwrap();
            // Native compilation revalidates the selected package evidence
            // against the materialized source. The tiny fixture must supply
            // the same path-bound facts as a real reviewed candidate.
            for slug in ["blog", "forum", "ai"] {
                let package = workspace.join("crates").join(slug);
                fs::create_dir_all(&package).unwrap();
                fs::write(
                    package.join("Cargo.toml"),
                    format!("[package]\nname = 'rustok-{slug}'\nversion = '0.1.0'\n"),
                )
                .unwrap();
                fs::write(
                    package.join("rustok-module.toml"),
                    format!("[module]\nslug = '{slug}'\nversion = '0.1.0'\n"),
                )
                .unwrap();
            }
            fs::write(
                workspace.join("apps/server/src/main.rs"),
                r#"
#[cfg(any(feature = "mod-forms", feature = "mod-tax"))]
compile_error!("Cargo used default features");
#[cfg(not(all(feature = "mod-blog", feature = "mod-forum", feature = "mod-ai")))]
compile_error!("Cargo lost a reviewed feature");
fn main() {
    assert!(!include_str!(env!("RUSTOK_MODULES_MANIFEST")).contains("replaced candidate"));
    print!("{}", include_str!(env!("RUSTOK_MODULES_MANIFEST")));
}
"#,
            )
            .unwrap();

            let version = Command::new("rustc").arg("-vV").output().unwrap();
            assert!(version.status.success());
            let version = String::from_utf8(version.stdout).unwrap();
            let target = version
                .lines()
                .find_map(|line| line.strip_prefix("host: "))
                .unwrap()
                .to_owned();
            let sysroot = Command::new("rustc")
                .args(["--print", "sysroot"])
                .output()
                .unwrap();
            assert!(sysroot.status.success());
            let toolchain =
                PathBuf::from(String::from_utf8(sysroot.stdout).unwrap().trim()).join("bin");
            let manifest = format!(
                r#"
schema = 2
app = "rustok-server"
[build]
profile = "release"
target = "{target}"
[build.server]
embed_admin = {embed}
[modules]
blog = {{ crate = "rustok-blog", source = "path", path = "crates/blog" }}
forum = {{ crate = "rustok-forum", source = "path", path = "crates/forum" }}
ai = {{ crate = "rustok-ai", source = "path", path = "crates/ai" }}
"#
            )
            .into_bytes();
            let manifest_path = workspace.join(".rustok-native-candidate.toml");
            fs::write(&manifest_path, &manifest).unwrap();
            let manifest_sha256 =
                super::super::digest_bytes(&manifest)["sha256:".len()..].to_owned();

            let tool = root.join("unused-publisher-and-signing-tool");
            fs::write(&tool, b"#!/bin/sh\nexit 97\n").unwrap();
            fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
            let tool_digest = digest_file(&tool).unwrap();
            let publisher_bytes = serde_json::to_vec(&crate::StaticDistributionPublisherConfig {
                contract: "rustok.static_distribution.publisher_config".into(),
                registry: "registry.example.com".into(),
                repository: "modules/dist".into(),
                artifact_file_name: "rustok-server".into(),
                credential_broker_path: tool.clone(),
                credential_broker_digest: tool_digest.clone(),
                cosign_path: tool.clone(),
                cosign_digest: tool_digest.clone(),
                cosign_key_reference:
                    "awskms:///arn:aws:kms:us-east-1:123456789012:key/uninvoked-test-only".into(),
                cosign_signing_mode: rustok_build_publication::CosignSigningMode::PrivateKeyOnly,
                cosign_signing_env_file: None,
                max_artifact_bytes: 8 * 1024 * 1024,
                max_evidence_bytes: 1024,
                publication_timeout_seconds: 30,
            })
            .unwrap();
            let publisher_config_path = root.join("publisher.json");
            fs::write(&publisher_config_path, &publisher_bytes).unwrap();
            let cargo_home = root.join("cargo-home");
            let cas_root = root.join("cas");
            fs::create_dir(&cargo_home).unwrap();
            fs::create_dir(&cas_root).unwrap();
            let mut features = vec!["mod-blog".into(), "mod-forum".into(), "mod-ai".into()];
            if embed {
                features.push("embed-admin".into());
            }
            let plan = BuildExecutionPlan {
                runtime_mode: BuildRuntimeMode::Full,
                cargo_package: "rustok-server".into(),
                cargo_profile: "release".into(),
                cargo_target: Some(target.clone()),
                cargo_no_default_features: true,
                cargo_features: features,
                cargo_command: "this display text must never be executed".into(),
                admin_build: None,
                storefront_build: None,
            };
            let config = StaticDistributionJobConfig {
                contract: "rustok.static_distribution.job_config".into(),
                cas_root,
                cargo_path: toolchain.join("cargo"),
                cargo_digest: String::new(),
                rustc_path: toolchain.join("rustc"),
                rustc_digest: String::new(),
                cargo_home,
                publisher_path: tool,
                publisher_digest: tool_digest.clone(),
                publisher_config_path,
                publisher_config_digest: super::super::digest_bytes(&publisher_bytes),
                toolchain_digest: tool_digest,
                build_target: target,
                native_iggy_broker: None,
                max_archive_bytes: 1024 * 1024,
                max_source_extracted_bytes: 1024 * 1024,
                max_total_extracted_bytes: 1024 * 1024,
                max_archive_entries: 100,
                command_timeout_seconds: 60,
            };
            Self {
                root,
                files: NativeCandidateFiles {
                    workspace,
                    manifest_path,
                    manifest_sha256,
                },
                manifest,
                config,
                plan,
            }
        }

        async fn compile(
            &self,
        ) -> Result<(PathBuf, String, NativeBuildObservation), StaticDistributionJobError> {
            compile_server(
                &self.files,
                &self.plan,
                &self.manifest,
                &super::super::digest_bytes(SOURCE_LOCK.as_bytes()),
                &self.config,
                8 * 1024 * 1024,
                None,
            )
            .await
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.root) {
                tracing::warn!(%error, "failed to remove native server fixture");
            }
        }
    }

    mod evidence;
    mod release;

    #[tokio::test]
    async fn native_stage_refuses_modified_lock_and_missing_embedded_admin_before_cargo() {
        let fixture = Fixture::new(true);
        let lock = fixture.files.workspace.join("Cargo.lock");
        fs::write(&lock, b"version = 4\n").unwrap();
        let error = fixture.compile().await.unwrap_err();
        assert!(error.to_string().contains("Cargo.lock"));
        assert!(!fixture.root.join("native-server-execution").exists());

        fs::write(lock, SOURCE_LOCK).unwrap();
        let dist = fixture.files.workspace.join("apps/admin/dist");
        fs::create_dir_all(&dist).unwrap();
        fs::write(dist.join("index.html"), b"<html></html>").unwrap();
        fs::write(dist.join("output.css"), b"body {}").unwrap();
        let error = fixture.compile().await.unwrap_err();
        assert!(error.to_string().contains("assets built for this attempt"));
        assert!(!fixture.root.join("native-server-execution").exists());
    }

    #[tokio::test]
    async fn offline_admin_recipe_binds_all_browser_bytes_to_the_server_attempt() {
        use rustok_build::{FrontendArtifactKind, FrontendBuildPlan, FrontendBuildTool};

        let mut fixture = Fixture::new(true);
        let workspace = &fixture.files.workspace;
        fs::create_dir_all(workspace.join("scripts/build")).unwrap();
        fs::create_dir_all(workspace.join("apps/admin")).unwrap();
        fs::write(workspace.join("apps/admin/package-lock.json"), b"{}").unwrap();
        let dist = workspace.join("apps/admin/dist");
        fs::create_dir(&dist).unwrap();
        fs::write(dist.join("stale.js"), b"previous candidate").unwrap();

        // Exercise the real pinned-process invocation and fresh output handoff,
        // not the very large Trunk build in this small linker fixture.
        fs::write(
            workspace.join("scripts/build/build-embedded-admin.sh"),
            r#"
set -euo pipefail
test "$#" = 5
test "$1:$2:$4" = "--offline:--tool-root:--target-dir"
test "${RUSTOK_MODULES_MANIFEST##*/}" = ".rustok-native-candidate.toml"
test "$(sha256sum < "$RUSTOK_MODULES_MANIFEST" | cut -d' ' -f1)" = "$RUSTOK_MODULES_MANIFEST_SHA256"
grep -Fq 'forum =' "$RUSTOK_MODULES_MANIFEST"
test "$(command -v cargo)" = "${HOME%/home}/bin/cargo"
test "$(command -v node)" = "${HOME%/home}/bin/node"
rm -rf apps/admin/dist
mkdir -p apps/admin/dist/snippets
printf 'Admin for Blog + Forum' > apps/admin/dist/index.html
printf 'body{}' > apps/admin/dist/output.css
printf 'new js' > apps/admin/dist/admin.js
printf 'new wasm' > apps/admin/dist/admin.wasm
printf 'fresh snippet' > apps/admin/dist/snippets/runtime.js
"#,
        )
        .unwrap();
        let tool_root = fixture.root.join("browser-tools");
        fs::create_dir_all(tool_root.join("bin")).unwrap();
        let npm_cache = fixture.root.join("npm-cache");
        fs::create_dir(&npm_cache).unwrap();
        let tool_digests = ["node", "npm", "trunk", "wasm-bindgen", "wasm-opt"]
            .map(|name| {
                let path = tool_root.join("bin").join(name);
                fs::copy(&fixture.config.publisher_path, &path).unwrap();
                (name, digest_file(&path).unwrap())
            })
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>();
        let tool_config = fixture.root.join("admin-tools.json");
        let tool_bytes = serde_json::to_vec(&serde_json::json!({
            "tool_root": tool_root, "npm_cache": npm_cache, "executable_digests": tool_digests
        }))
        .unwrap();
        fs::write(&tool_config, &tool_bytes).unwrap();
        assert!(NativeAdminToolchain::load(&tool_config, &"0".repeat(71)).is_err());
        let tools =
            NativeAdminToolchain::load(&tool_config, &super::super::digest_bytes(&tool_bytes))
                .unwrap();

        let manifest = rustok_manifest::parse_modules_manifest(
            std::str::from_utf8(&fixture.manifest).unwrap(),
        )
        .unwrap();
        fixture.plan.admin_build = Some(FrontendBuildPlan {
            surface: "admin".into(),
            tool: FrontendBuildTool::Trunk,
            package: "rustok-admin".into(),
            workspace_path: "apps/admin".into(),
            profile: "release".into(),
            target: None,
            artifact_path: "apps/admin/dist".into(),
            artifact_kind: FrontendArtifactKind::Directory,
            cargo_no_default_features: true,
            cargo_features: rustok_manifest::native_build::leptos_features(
                rustok_manifest::native_build::LeptosSurface::Admin,
                "hydrate",
                |slug| manifest.modules.contains_key(slug),
            ),
            command: "display only; never execute this".into(),
        });
        validate_admin_plan(&fixture.manifest, &fixture.plan).unwrap();
        let mut mismatch = fixture.plan.clone();
        mismatch
            .admin_build
            .as_mut()
            .unwrap()
            .cargo_features
            .retain(|feature| feature != "ui-forum");
        assert!(validate_admin_plan(&fixture.manifest, &mismatch).is_err());

        let digest = build_admin_assets(&fixture.files, &fixture.config, &tools)
            .await
            .unwrap();
        assert!(!dist.join("stale.js").exists());
        let lock_digest = super::super::digest_bytes(SOURCE_LOCK.as_bytes());
        let source = workspace.join("apps/server/src/main.rs");
        let program = fs::read_to_string(&source).unwrap();
        fs::write(&source, program.replace(
            "fn main() {", "fn main() { assert_eq!(include_str!(\"../../admin/dist/index.html\"), \"Admin for Blog + Forum\");"
        )).unwrap();
        let (_, _, _) = compile_server(
            &fixture.files,
            &fixture.plan,
            &fixture.manifest,
            &lock_digest,
            &fixture.config,
            8 * 1024 * 1024,
            Some(&digest),
        )
        .await
        .unwrap();

        let snippet = dist.join("snippets/runtime.js");
        fs::write(&snippet, b"substituted!").unwrap();
        let error = verify_admin_assets(workspace, &fixture.plan, Some(&digest)).unwrap_err();
        assert!(error.to_string().contains("differ from this attempt"));
        std::os::unix::fs::symlink(&snippet, dist.join("redirect.js")).unwrap();
        assert!(admin_assets_digest(workspace).is_err());
        assert!(
            build_admin_assets(&fixture.files, &fixture.config, &tools)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn successful_cargo_cannot_return_a_binary_after_admin_asset_drift() {
        let fixture = Fixture::new(true);
        let workspace = &fixture.files.workspace;
        let dist = workspace.join("apps/admin/dist");
        fs::create_dir_all(&dist).unwrap();
        for name in ["index.html", "output.css", "admin.js", "admin.wasm"] {
            fs::write(dist.join(name), b"reviewed example bytes").unwrap();
        }
        let digest = admin_assets_digest(workspace).unwrap();
        fs::write(
            workspace.join("apps/server/build.rs"),
            r#"fn main() { std::fs::write("../admin/dist/admin.js", b"changed by build").unwrap(); }"#,
        ).unwrap();
        let error = compile_server(
            &fixture.files,
            &fixture.plan,
            &fixture.manifest,
            &super::super::digest_bytes(SOURCE_LOCK.as_bytes()),
            &fixture.config,
            8 * 1024 * 1024,
            Some(&digest),
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("assets differ from this attempt")
        );
    }

    #[tokio::test]
    async fn native_stage_refuses_manifest_substitution_before_cargo() {
        let fixture = Fixture::new(false);
        fs::write(&fixture.files.manifest_path, b"replaced candidate").unwrap();
        let error = fixture.compile().await.unwrap_err();
        assert!(error.to_string().contains("exact bytes"));
        assert!(!fixture.root.join("native-server-execution").exists());
    }
}
