use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::fixed_process::{FixedCommandOutcome, run_fixed_command};
use rustok_build::{BuildExecutionPlan, FrontendArtifactKind, FrontendBuildTool};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::{
    StaticDistributionJobConfig, StaticDistributionJobError, digest_bounded_regular, digest_bytes,
    io_error, read_bounded_regular, validate_directory, validate_fixed_file,
    workspace::NativeCandidateFiles,
};

const TOOLS: [&str; 5] = ["node", "npm", "trunk", "wasm-bindgen", "wasm-opt"];
const MAX_CONFIG_BYTES: u64 = 32 * 1024;
const MAX_NPM_LOCK_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ASSET_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_DEPTH: usize = 16;

/// Image-owned tools for the native embedded Admin build, not candidate input.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeAdminToolchain {
    tool_root: PathBuf,
    npm_cache: PathBuf,
    executable_digests: BTreeMap<String, String>,
}

impl NativeAdminToolchain {
    /// Load deployment-owned configuration with its independently pinned digest.
    pub fn load(path: &Path, expected_digest: &str) -> Result<Self, StaticDistributionJobError> {
        let tools = Self::load_pinned(path, expected_digest)?;
        tools.validate()?;
        Ok(tools)
    }

    /// Read only the independently pinned config. Validate actual executables
    /// in build_admin_assets before any child process is started.
    pub(super) fn load_pinned(
        path: &Path,
        expected_digest: &str,
    ) -> Result<Self, StaticDistributionJobError> {
        let bytes = read_bounded_regular(path, MAX_CONFIG_BYTES)?;
        if digest_bytes(&bytes) != expected_digest {
            return Err(config_error("native Admin toolchain config digest differs"));
        }
        let tools: Self = serde_json::from_slice(&bytes)
            .map_err(|error| config_error(&format!("invalid Admin toolchain config: {error}")))?;
        Ok(tools)
    }

    fn validate(&self) -> Result<(), StaticDistributionJobError> {
        if !self.tool_root.is_absolute()
            || !self.npm_cache.is_absolute()
            || self.executable_digests.len() != TOOLS.len()
        {
            return Err(config_error(
                "native Admin toolchain paths or tool set are invalid",
            ));
        }
        validate_directory(&self.tool_root, "native Admin tool root")?;
        let bin = self.tool_root.join("bin");
        validate_directory(&bin, "native Admin tool bin")?;
        validate_directory(&self.npm_cache, "native Admin npm cache")?;
        for tool in TOOLS {
            let digest = self
                .executable_digests
                .get(tool)
                .ok_or_else(|| config_error("missing native Admin tool digest"))?;
            validate_fixed_file(&bin.join(tool), digest, tool)?;
        }
        Ok(())
    }
}

pub(super) fn requires_embedded_admin(plan: &BuildExecutionPlan) -> bool {
    plan.cargo_features
        .iter()
        .any(|feature| feature == "embed-admin")
}

pub(super) fn validate_admin_plan(
    manifest_bytes: &[u8],
    plan: &BuildExecutionPlan,
) -> Result<(), StaticDistributionJobError> {
    use rustok_manifest::{
        native_build::{LeptosSurface, leptos_features},
        parse_modules_manifest,
    };

    let manifest = parse_modules_manifest(
        std::str::from_utf8(manifest_bytes).map_err(|_| invalid("native manifest is not UTF-8"))?,
    )
    .map_err(|error| invalid(&error.to_string()))?;
    let features = leptos_features(LeptosSurface::Admin, "hydrate", |slug| {
        manifest.modules.contains_key(slug)
    });
    let admin = plan
        .admin_build
        .as_ref()
        .ok_or_else(|| invalid("missing reviewed embedded Admin plan"))?;
    if admin.surface != "admin"
        || admin.tool != FrontendBuildTool::Trunk
        || admin.package != "rustok-admin"
        || admin.workspace_path != "apps/admin"
        || admin.profile != "release"
        || admin.target.is_some()
        || admin.artifact_path != "apps/admin/dist"
        || admin.artifact_kind != FrontendArtifactKind::Directory
        || !admin.cargo_no_default_features
        || admin.cargo_features != features
    {
        return Err(invalid(
            "embedded Admin plan differs from the reviewed hydration build",
        ));
    }
    // The printable command is deliberately not executed.
    Ok(())
}

pub(super) async fn build_admin_assets(
    files: &NativeCandidateFiles,
    config: &StaticDistributionJobConfig,
    tools: &NativeAdminToolchain,
) -> Result<String, StaticDistributionJobError> {
    tools.validate()?;
    let workspace = &files.workspace;
    let npm_lock = workspace.join("apps/admin/package-lock.json");
    let reviewed_npm_lock = digest_bounded_regular(&npm_lock, MAX_NPM_LOCK_BYTES)?;
    let script = workspace.join("scripts/build/build-embedded-admin.sh");
    for parent in ["scripts", "scripts/build", "apps", "apps/admin"] {
        validate_directory(&workspace.join(parent), "native Admin source directory")?;
    }
    read_bounded_regular(&script, 64 * 1024)?;
    let attempt = workspace
        .parent()
        .ok_or_else(|| invalid("native workspace has no job directory"))?
        .join("native-admin-execution");
    fs::create_dir(&attempt).map_err(io_error)?;
    let home = attempt.join("home");
    let bin = attempt.join("bin");
    fs::create_dir(&home).map_err(io_error)?;
    fs::create_dir(&bin).map_err(io_error)?;
    stage_tool_paths(&bin, config, tools)?;
    let path = std::env::join_paths([bin.as_path(), Path::new("/usr/bin"), Path::new("/bin")])
        .map_err(io_error)?;
    let target = attempt.join("target");
    let mut command = Command::new("/bin/bash");
    command
        .arg(script)
        .args(["--offline", "--tool-root"])
        .arg(&tools.tool_root)
        .arg("--target-dir")
        .arg(&target)
        .current_dir(workspace)
        .env_clear()
        .env("PATH", path)
        .env("HOME", home)
        .env("TMPDIR", &attempt)
        .env("CARGO_HOME", &config.cargo_home)
        .env("CARGO", &config.cargo_path)
        .env("RUSTC", &config.rustc_path)
        .env("CARGO_TARGET_DIR", target)
        .env("npm_config_cache", &tools.npm_cache)
        .env("RAYON_NUM_THREADS", "1")
        .env("RUSTOK_MODULES_MANIFEST", &files.manifest_path)
        .env("RUSTOK_MODULES_MANIFEST_SHA256", &files.manifest_sha256)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match run_fixed_command(&mut command, config.command_timeout())
        .await
        .map_err(StaticDistributionJobError::Command)?
    {
        FixedCommandOutcome::Succeeded => {}
        FixedCommandOutcome::Failed(_) => {
            return Err(StaticDistributionJobError::Command(
                "offline embedded Admin build failed".into(),
            ));
        }
        FixedCommandOutcome::TimedOut => {
            return Err(StaticDistributionJobError::Command(
                "offline embedded Admin build timed out".into(),
            ));
        }
    }
    if reviewed_npm_lock != digest_bounded_regular(&npm_lock, MAX_NPM_LOCK_BYTES)? {
        return Err(invalid(
            "embedded Admin npm lock changed during compilation",
        ));
    }
    admin_assets_digest(workspace)
}

#[cfg(unix)]
fn stage_tool_paths(
    bin: &Path,
    config: &StaticDistributionJobConfig,
    tools: &NativeAdminToolchain,
) -> Result<(), StaticDistributionJobError> {
    use std::os::unix::fs::symlink;
    symlink(&config.cargo_path, bin.join("cargo")).map_err(io_error)?;
    symlink(&config.rustc_path, bin.join("rustc")).map_err(io_error)?;
    for tool in TOOLS {
        symlink(tools.tool_root.join("bin").join(tool), bin.join(tool)).map_err(io_error)?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn stage_tool_paths(
    _: &Path,
    _: &StaticDistributionJobConfig,
    _: &NativeAdminToolchain,
) -> Result<(), StaticDistributionJobError> {
    Err(config_error("native Admin toolchain requires Unix"))
}

/// Bind every deployed file, including nested snippets and rich-text assets.
pub(super) fn admin_assets_digest(workspace: &Path) -> Result<String, StaticDistributionJobError> {
    for parent in ["apps", "apps/admin", "apps/admin/dist"] {
        validate_directory(&workspace.join(parent), "embedded Admin output directory")?;
    }
    let mut inventory = BTreeMap::<String, (u64, String)>::new();
    let root = workspace.join("apps/admin/dist");
    scan_assets(&root, &root, 0, &mut 0, &mut 0, &mut inventory)?;
    let has_ext = |ext: &str| {
        inventory
            .iter()
            .any(|(path, (len, _))| !path.contains('/') && path.ends_with(ext) && *len > 0)
    };
    if !["index.html", "output.css"]
        .iter()
        .all(|name| inventory.get(*name).is_some_and(|(len, _)| *len > 0))
        || !has_ext(".js")
        || !has_ext(".wasm")
    {
        return Err(invalid(
            "embedded Admin output requires HTML, CSS, JavaScript and Wasm",
        ));
    }
    let bytes = serde_json::to_vec(&inventory).map_err(io_error)?;
    Ok(digest_bytes(&bytes))
}

fn scan_assets(
    root: &Path,
    dir: &Path,
    depth: usize,
    entries: &mut usize,
    total: &mut u64,
    result: &mut BTreeMap<String, (u64, String)>,
) -> Result<(), StaticDistributionJobError> {
    if depth > MAX_DEPTH {
        return Err(invalid(
            "embedded Admin assets exceed allowed directory depth",
        ));
    }
    for entry in fs::read_dir(dir).map_err(io_error)? {
        *entries += 1;
        if *entries > MAX_ENTRIES {
            return Err(invalid(
                "embedded Admin asset inventory exceeds allowed entry count",
            ));
        }
        let path = entry.map_err(io_error)?.path();
        let meta = fs::symlink_metadata(&path).map_err(io_error)?;
        if meta.is_dir() {
            scan_assets(root, &path, depth + 1, entries, total, result)?;
            continue;
        }
        if !meta.is_file() {
            return Err(invalid(
                "embedded Admin assets must be regular files or directories",
            ));
        }
        let key = path
            .strip_prefix(root)
            .map_err(io_error)?
            .to_str()
            .ok_or_else(|| invalid("embedded Admin asset path must be UTF-8"))?;
        let len = meta.len();
        *total = total
            .checked_add(len)
            .filter(|total| *total <= MAX_ASSET_BYTES)
            .ok_or_else(|| invalid("embedded Admin assets exceed allowed output size"))?;
        result.insert(key.to_owned(), (len, hash_asset(&path, len)?));
    }
    Ok(())
}

fn hash_asset(path: &Path, len: u64) -> Result<String, StaticDistributionJobError> {
    let mut data = fs::File::open(path).map_err(io_error)?.take(len + 1);
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut observed = 0;
    loop {
        let read = data.read(&mut buffer).map_err(io_error)?;
        if read == 0 {
            break;
        }
        observed += read as u64;
        hash.update(&buffer[..read]);
    }
    if observed != len {
        return Err(invalid("embedded Admin asset changed while being hashed"));
    }
    Ok(format!("sha256:{}", hex::encode(hash.finalize())))
}

fn invalid(message: &str) -> StaticDistributionJobError {
    StaticDistributionJobError::InvalidInput(message.to_owned())
}

fn config_error(message: &str) -> StaticDistributionJobError {
    StaticDistributionJobError::InvalidConfig(message.to_owned())
}
