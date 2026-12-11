use std::{
    fs,
    path::{Path, PathBuf},
};

use rustok_build::{BuildExecutionPlan, NativeCandidateOverlayBinding};
use rustok_modules::NativeCandidateWork;

use super::{
    MAX_CARGO_LOCK_BYTES, PreparedNativeCandidateWorkspace, StaticDistributionJobConfig,
    StaticDistributionJobError, WORKSPACE_LOCK_FILE, digest_bounded_regular, digest_file, io_error,
    pipeline::{FixedCommandOutcome, run_fixed_cargo},
    validate_directory,
    workspace::{NativeCandidateFiles, validate_native_workspace_plan},
};

/// Output of the unpublished native server build stage. This is neither test
/// evidence nor a role bundle and must not be passed to the promotion publisher.
#[derive(Debug)]
pub struct NativeCandidateServerArtifact {
    binary: PathBuf,
    digest: String,
    lock_digest: String,
    binding: NativeCandidateOverlayBinding,
    lease_id: uuid::Uuid,
    toolchain_digest: String,
    target: String,
}

impl NativeCandidateServerArtifact {
    pub fn binary(&self) -> &Path {
        &self.binary
    }
    pub fn digest(&self) -> &str {
        &self.digest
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
    pub fn toolchain_digest(&self) -> &str {
        &self.toolchain_digest
    }
    pub fn target(&self) -> &str {
        &self.target
    }
}

/// Compile exactly the owner-claimed native server plan with the pinned offline
/// Cargo toolchain. Prepared Admin assets, if required by the plan, must
/// already be in the isolated workspace. This step neither builds nor attests
/// those assets, renews the owner lease, publishes, or changes serving state.
pub async fn compile_native_candidate_server(
    prepared: &PreparedNativeCandidateWorkspace,
    work: &NativeCandidateWork,
    config: &StaticDistributionJobConfig,
) -> Result<NativeCandidateServerArtifact, StaticDistributionJobError> {
    let source = work.source();
    if source.admission().binding != prepared.binding
        || work.lease().build_id != prepared.binding.build_id
    {
        return Err(invalid(
            "native server stage requires the claim for the prepared candidate",
        ));
    }
    let release = source.release_input();
    let plan = release.execution_plan();
    config.validate_runtime()?;
    let publisher = crate::publisher::StaticDistributionPublisherConfig::load(
        &config.publisher_config_path,
        &config.publisher_config_digest,
    )
    .map_err(|error| StaticDistributionJobError::InvalidConfig(error.to_string()))?;
    let (binary, digest) = compile_server(
        &prepared.files,
        plan,
        release.manifest_bytes(),
        &prepared.source_lock_digest,
        config,
        publisher.max_artifact_bytes,
    )
    .await?;
    Ok(NativeCandidateServerArtifact {
        binary,
        digest,
        lock_digest: prepared.source_lock_digest.clone(),
        binding: prepared.binding.clone(),
        lease_id: work.lease().lease_id,
        toolchain_digest: config.toolchain_digest.clone(),
        target: config.build_target.clone(),
    })
}

async fn compile_server(
    files: &NativeCandidateFiles,
    plan: &BuildExecutionPlan,
    manifest: &[u8],
    lock_digest: &str,
    config: &StaticDistributionJobConfig,
    max_binary_bytes: u64,
) -> Result<(PathBuf, String), StaticDistributionJobError> {
    if plan.cargo_profile != "release" || !config.build_target.contains("-linux-") {
        return Err(invalid(
            "native server stage currently requires a Linux release profile",
        ));
    }
    validate_native_workspace_plan(files, manifest, plan, config)?;
    verify_source_lock(&files.workspace, lock_digest)?;
    let embed_admin = plan
        .cargo_features
        .iter()
        .any(|feature| feature == "embed-admin");
    if embed_admin {
        validate_embedded_admin_output(&files.workspace)?;
    }

    // Outside the CAS tree so a checked-in target directory cannot supply
    // caches or the final executable. Never adopt an earlier attempt's files.
    let job_dir = files
        .workspace
        .parent()
        .ok_or_else(|| invalid("native workspace has no job directory"))?;
    validate_directory(job_dir, "native candidate job directory")?;
    let execution_dir = job_dir.join("native-server-execution");
    fs::create_dir(&execution_dir).map_err(io_error)?;
    let outcome = run_fixed_cargo(
        &server_args(plan, &config.build_target),
        &files.workspace,
        config,
        &execution_dir,
        Some(&files.manifest_path),
    )
    .await?;
    match outcome {
        FixedCommandOutcome::Succeeded => {}
        FixedCommandOutcome::Failed => {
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

    verify_source_lock(&files.workspace, lock_digest)?;
    validate_native_workspace_plan(files, manifest, plan, config)?;
    if embed_admin {
        validate_embedded_admin_output(&files.workspace)?;
    }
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
    let digest = digest_file(&binary)?;
    Ok((binary, digest))
}

fn server_args(plan: &BuildExecutionPlan, target: &str) -> Vec<String> {
    let mut args = [
        "build",
        "--locked",
        "--offline",
        "--release",
        "-p",
        "rustok-server",
        "--bin",
        "rustok-server",
        "--target",
        target,
    ]
    .map(str::to_owned)
    .to_vec();
    rustok_build::execution::append_cargo_selection(&mut args, true, &plan.cargo_features);
    args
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

fn validate_embedded_admin_output(workspace: &Path) -> Result<(), StaticDistributionJobError> {
    let app = workspace.join("apps/admin");
    for path in [workspace.join("apps"), app.clone(), app.join("dist")] {
        validate_directory(&path, "embedded Admin output parent")?;
    }
    let dist = app.join("dist");
    for name in ["index.html", "output.css"] {
        validate_output_file(&dist.join(name), 8 * 1024 * 1024)?;
    }
    let mut javascript = false;
    let mut wasm = false;
    for entry in fs::read_dir(&dist).map_err(io_error)? {
        let path = entry.map_err(io_error)?.path();
        match path.extension().and_then(|ext| ext.to_str()) {
            Some("js") => {
                validate_output_file(&path, 128 * 1024 * 1024)?;
                javascript = true;
            }
            Some("wasm") => {
                validate_output_file(&path, 128 * 1024 * 1024)?;
                wasm = true;
            }
            _ => {}
        }
    }
    if !javascript || !wasm {
        return Err(invalid(
            "embedded Admin output must contain JavaScript and Wasm",
        ));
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

    const SOURCE_LOCK: &str =
        "version = 4\n\n[[package]]\nname = \"rustok-server\"\nversion = \"0.0.0\"\n";
    const SOURCE_DEFAULT: &[u8] = b"schema = 2\n[modules]\n";
    const SERVER_TOML: &str = r#"
[package]
name = "rustok-server"
version = "0.0.0"
edition = "2024"

[features]
default = ["mod-blog", "mod-forum", "mod-forms", "mod-tax"]
mod-blog = []
mod-forum = []
mod-forms = []
mod-tax = []
mod-ai_blog_connector = ["mod-blog"]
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
            fs::write(
                workspace.join("apps/server/src/main.rs"),
                r#"
#[cfg(any(feature = "mod-forms", feature = "mod-tax"))]
compile_error!("Cargo used default features");
#[cfg(not(all(feature = "mod-blog", feature = "mod-forum", feature = "mod-ai_blog_connector")))]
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
            let manifest = format!(r#"
schema = 2
app = "rustok-server"
[build]
profile = "release"
target = "{target}"
[build.server]
embed_admin = {embed}
[modules]
blog = {{ crate = "rustok-blog" }}
forum = {{ crate = "rustok-forum" }}
ai = {{ crate = "rustok-ai" }}
ai_blog_connector = {{ crate = "rustok-ai-blog-connector", path = "crates/example-connector", automatic_connector = true, depends_on = ["ai", "blog"] }}
"#).into_bytes();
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
            let mut features = vec![
                "mod-blog".into(),
                "mod-forum".into(),
                "mod-ai_blog_connector".into(),
            ];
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

        async fn compile(&self) -> Result<(PathBuf, String), StaticDistributionJobError> {
            compile_server(
                &self.files,
                &self.plan,
                &self.manifest,
                &super::super::digest_bytes(SOURCE_LOCK.as_bytes()),
                &self.config,
                8 * 1024 * 1024,
            )
            .await
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.root) {
                eprintln!("failed to remove native server fixture: {error}");
            }
        }
    }

    #[tokio::test]
    async fn pinned_offline_cargo_links_exact_candidate_fixture_and_rejects_output_reuse() {
        let fixture = Fixture::new(false);
        let (binary, digest) = fixture.compile().await.unwrap();
        assert_eq!(digest, digest_file(&binary).unwrap());
        let output = Command::new(binary).output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, fixture.manifest);
        assert_eq!(
            fs::read(fixture.files.workspace.join("modules.toml")).unwrap(),
            SOURCE_DEFAULT
        );
        assert!(fixture.compile().await.is_err());
    }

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
        assert!(error.to_string().contains("JavaScript and Wasm"));
        assert!(!fixture.root.join("native-server-execution").exists());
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
