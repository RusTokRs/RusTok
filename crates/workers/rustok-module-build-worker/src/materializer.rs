use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{process::run_process, tool::PinnedTool};
use rustok_modules::{ModuleBuildNetworkPolicy, ModuleBuildRequest};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::time::Instant;

const MATERIALIZER_PROTOCOL_VERSION: u32 = 3;
const MAX_CACHE_ENTRIES: usize = 65_536;

/// Deployment-owned client for a separately isolated OCI dependency
/// materializer. This adapter never lets Cargo in the build worker use egress.
#[derive(Debug)]
pub struct OciScopedDependencyMaterializer {
    executable: PinnedTool,
}

#[derive(Debug, thiserror::Error)]
pub enum DependencyMaterializationError {
    #[error("dependency endpoint denied by network policy")]
    EndpointDenied,
    #[error("dependency materialization resource limit exceeded")]
    ResourceLimit,
    #[error("internal dependency materialization failure: {0}")]
    Internal(String),
}

impl OciScopedDependencyMaterializer {
    pub fn new(executable_path: PathBuf, executable_digest: String) -> Result<Self, String> {
        Ok(Self {
            executable: PinnedTool::new(
                executable_path,
                executable_digest,
                "module dependency materializer",
            )?,
        })
    }

    pub(crate) fn is_ready(&self) -> bool {
        self.executable.check().is_ok()
    }
    pub(crate) fn digest(&self) -> &str {
        self.executable.digest()
    }

    pub async fn materialize(
        &self,
        source_dir: &Path,
        job_dir: &Path,
        request: &ModuleBuildRequest,
        execution_fence_digest: &str,
        maximum_cache_bytes: u64,
        deadline: Instant,
    ) -> Result<PathBuf, DependencyMaterializationError> {
        let ModuleBuildNetworkPolicy::ScopedDependencyMaterialization { endpoints } =
            &request.network_policy
        else {
            return Err(DependencyMaterializationError::EndpointDenied);
        };
        if Instant::now() >= deadline {
            return Err(DependencyMaterializationError::ResourceLimit);
        }
        let cargo_home = job_dir.join("materialized-cargo-home");
        prepare_empty_cache(&cargo_home)?;
        let request_json = serde_json::to_vec(request)
            .map_err(|error| DependencyMaterializationError::Internal(error.to_string()))?;
        let request_digest = materializer_request_digest(&request_json);
        let endpoints_json = serde_json::to_string(endpoints)
            .map_err(|error| DependencyMaterializationError::Internal(error.to_string()))?;
        self.executable
            .check()
            .map_err(DependencyMaterializationError::Internal)?;
        let mut command = Command::new(self.executable.path());
        command
            .current_dir(job_dir)
            .env_clear()
            .env(
                "RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_PROTOCOL_VERSION",
                MATERIALIZER_PROTOCOL_VERSION.to_string(),
            )
            .env(
                "RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_REQUEST_DIGEST",
                &request_digest,
            )
            .env(
                "RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_EXECUTION_FENCE_DIGEST",
                execution_fence_digest,
            )
            .env(
                "RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_SOURCE_DIR",
                source_dir,
            )
            .env(
                "RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_CARGO_HOME",
                &cargo_home,
            )
            .env(
                "RUSTOK_MODULE_DEPENDENCY_MATERIALIZER_ENDPOINTS_JSON",
                endpoints_json,
            );
        // Local settlement does not prove that a remote OCI dependency job
        // stopped; interruption is infrastructure uncertainty, not denial.
        let output = run_process(
            &mut command,
            Some(&request_json),
            deadline,
            request.limits.output_bytes,
        )
        .await
        .map_err(|error| DependencyMaterializationError::Internal(error.to_string()))?;
        if !output.status.success() {
            return Err(DependencyMaterializationError::Internal(
                "dependency materializer exited unsuccessfully".to_string(),
            ));
        }
        let receipt: MaterializationReceipt =
            serde_json::from_slice(&output.stdout).map_err(|_| {
                DependencyMaterializationError::Internal(
                    "dependency materializer returned invalid receipt".to_string(),
                )
            })?;
        if receipt.protocol_version != MATERIALIZER_PROTOCOL_VERSION
            || receipt.request_digest != request_digest
            || receipt.execution_fence_digest != execution_fence_digest
            || receipt.request_id != request.request_id.to_string()
            || receipt.attempt != request.attempt
            || receipt.source_digest != request.source.digest
            || receipt.dependency_lock_digest != request.dependency_policy.lock_digest
            || receipt.endpoints.as_slice() != endpoints.as_slice()
        {
            return Err(DependencyMaterializationError::Internal(
                "dependency materializer receipt does not match the exact request".into(),
            ));
        }
        if !matches!(receipt.outcome, MaterializationOutcome::Materialized) {
            return Err(DependencyMaterializationError::EndpointDenied);
        }
        let maximum_bytes = maximum_cache_bytes.min(request.limits.disk_bytes);
        let checked_home = cargo_home.clone();
        tokio::task::spawn_blocking(move || {
            validate_materialized_cache(&checked_home, maximum_bytes)
        })
        .await
        .map_err(|_| {
            DependencyMaterializationError::Internal(
                "materialized cache validation unconfirmed".into(),
            )
        })??;
        Ok(cargo_home)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum MaterializationOutcome {
    Materialized,
    EndpointDenied,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterializationReceipt {
    protocol_version: u32,
    request_digest: String,
    execution_fence_digest: String,
    request_id: String,
    attempt: u32,
    source_digest: String,
    dependency_lock_digest: String,
    endpoints: Vec<String>,
    outcome: MaterializationOutcome,
}

fn materializer_request_digest(request_json: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"rustok.module.build.materializer-request.v1\0");
    hasher.update((request_json.len() as u64).to_be_bytes());
    hasher.update(request_json);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn prepare_empty_cache(path: &Path) -> Result<(), DependencyMaterializationError> {
    fs::create_dir(path)
        .map_err(|error| DependencyMaterializationError::Internal(error.to_string()))
}

pub(crate) fn validate_materialized_cache(
    path: &Path,
    maximum_bytes: u64,
) -> Result<u64, DependencyMaterializationError> {
    crate::policy::validate_offline_cargo_home(path)
        .map_err(DependencyMaterializationError::Internal)?;
    let mut pending = vec![path.to_path_buf()];
    let mut entries = 0_usize;
    let mut bytes = 0_u64;
    while let Some(directory) = pending.pop() {
        let metadata = fs::symlink_metadata(&directory).map_err(|_| {
            DependencyMaterializationError::Internal(
                "materialized cache directory cannot be inspected".into(),
            )
        })?;
        if !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(DependencyMaterializationError::Internal(
                "materialized cache directory changed".into(),
            ));
        }
        for entry in fs::read_dir(&directory)
            .map_err(|error| DependencyMaterializationError::Internal(error.to_string()))?
        {
            let entry = entry
                .map_err(|error| DependencyMaterializationError::Internal(error.to_string()))?;
            entries = entries
                .checked_add(1)
                .ok_or(DependencyMaterializationError::ResourceLimit)?;
            if entries > MAX_CACHE_ENTRIES {
                return Err(DependencyMaterializationError::ResourceLimit);
            }
            let entry_path = entry.path();
            let entry_metadata = fs::symlink_metadata(&entry_path)
                .map_err(|error| DependencyMaterializationError::Internal(error.to_string()))?;
            if entry_metadata.file_type().is_symlink() {
                return Err(DependencyMaterializationError::Internal(
                    "materialized cache contains a symbolic link".into(),
                ));
            }
            if entry_metadata.is_dir() {
                pending.push(entry_path);
            } else if entry_metadata.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if entry_metadata.nlink() != 1 {
                        return Err(DependencyMaterializationError::Internal(
                            "materialized cache contains a linked file".into(),
                        ));
                    }
                }
                bytes = bytes
                    .checked_add(entry_metadata.len())
                    .ok_or(DependencyMaterializationError::ResourceLimit)?;
                if bytes > maximum_bytes {
                    return Err(DependencyMaterializationError::ResourceLimit);
                }
            } else {
                return Err(DependencyMaterializationError::Internal(
                    "materialized cache contains a special file".into(),
                ));
            }
        }
    }
    Ok(bytes)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn cache_links_and_config_are_invalid_worker_evidence_not_endpoint_denial() {
        let root = std::env::temp_dir().join(format!(
            "rustok-materialized-cache-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("original"), b"fixture").unwrap();
        assert!(validate_materialized_cache(&root, 1024).is_ok());
        fs::hard_link(root.join("original"), root.join("hard")).unwrap();
        assert!(matches!(
            validate_materialized_cache(&root, 1024),
            Err(DependencyMaterializationError::Internal(_))
        ));
        fs::remove_file(root.join("hard")).unwrap();
        std::os::unix::fs::symlink(root.join("missing"), root.join("config.toml")).unwrap();
        assert!(matches!(
            validate_materialized_cache(&root, 1024),
            Err(DependencyMaterializationError::Internal(_))
        ));
        fs::remove_file(root.join("config.toml")).unwrap();
        assert!(matches!(
            validate_materialized_cache(&root, 2),
            Err(DependencyMaterializationError::ResourceLimit)
        ));
        fs::remove_dir_all(root).unwrap();
    }
}
