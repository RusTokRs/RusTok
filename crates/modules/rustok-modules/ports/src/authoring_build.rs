//! Selected authoring build submission contract. Source archive preparation is
//! a trusted local host operation; the handle is never serialized or admitted
//! as a caller-supplied path. Only the selected owner publishes CAS and queues.
use crate::{
    ArtifactReleaseRef, ModuleBuildRequest, ModuleBuildScenario, ModuleCommandContext,
    is_sha256_digest,
};
use async_trait::async_trait;
use rustok_api::is_valid_module_slug;
use rustok_build_source::{
    ArchiveLimits, CasArchiveError, SourceArchiveBuilder, SourceArchiveError, SourceTreeError,
    SourceTreeFile, SourceTreeMaterializer,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::Arc};
use thiserror::Error;
use uuid::Uuid;

pub const MODULE_AUTHORING_BUILD_MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
pub const MODULE_AUTHORING_BUILD_MAX_SOURCE_BYTES: u64 = 512 * 1024 * 1024;
pub const MODULE_AUTHORING_BUILD_MAX_SOURCE_ENTRIES: u32 = 16_384;

/// Transport-neutral authoring facts accepted before the owner constructs the
/// complete immutable worker request. Resource, network, registry, validation,
/// WIT, ABI, and target policy are owner-selected and cannot be supplied by an
/// authoring client.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleAuthoringBuildCommand {
    pub context: ModuleCommandContext,
    pub project_id: String,
    pub source_digest: String,
    pub scenario: ModuleBuildScenario,
    pub expected_module_slug: String,
    pub expected_version: String,
    /// Optional immutable Rhai predecessor for a reviewed Rust/WASM rewrite.
    pub parent_release: Option<ArtifactReleaseRef>,
    pub rust_toolchain: String,
    pub sdk_version: String,
    pub template_version: String,
    pub dependency_lock_digest: String,
}

/// A host-prepared deterministic source archive accepted by the owner build
/// boundary. This type is intentionally not serializable: transports and
/// Alloy may provide reviewed source only through a host materializer, never
/// by supplying an arbitrary filesystem path in a build command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedModuleSourceArchive {
    archive_path: PathBuf,
    source_digest: String,
}

impl PreparedModuleSourceArchive {
    pub fn new(
        archive_path: PathBuf,
        source_digest: impl Into<String>,
    ) -> Result<Self, ModuleAuthoringBuildError> {
        let source_digest = source_digest.into();
        if archive_path.as_os_str().is_empty()
            || !archive_path.is_absolute()
            || !is_sha256_digest(&source_digest)
        {
            return Err(ModuleAuthoringBuildError::InvalidCommand);
        }
        Ok(Self {
            archive_path,
            source_digest,
        })
    }

    pub fn source_digest(&self) -> &str {
        &self.source_digest
    }

    fn from_verified_archive(archive_path: PathBuf, source_digest: String) -> Self {
        Self {
            archive_path,
            source_digest,
        }
    }

    pub fn archive_path(&self) -> &std::path::Path {
        &self.archive_path
    }
}

/// The owner-selected deterministic source archive profile for remote module
/// builds. Host materializers use this boundary before submitting a build, so
/// every source archive is created under the same limits that the owner later
/// scans and publishes into source CAS.
#[derive(Clone, Copy, Debug)]
pub struct ModuleAuthoringSourceArchiveBuilder {
    limits: ArchiveLimits,
}

impl ModuleAuthoringSourceArchiveBuilder {
    pub fn new() -> Result<Self, ModuleAuthoringBuildError> {
        Ok(Self {
            limits: ArchiveLimits::new(
                MODULE_AUTHORING_BUILD_MAX_ARCHIVE_BYTES,
                MODULE_AUTHORING_BUILD_MAX_SOURCE_BYTES,
                MODULE_AUTHORING_BUILD_MAX_SOURCE_ENTRIES,
            )?,
        })
    }

    pub fn limits(&self) -> ArchiveLimits {
        self.limits
    }

    pub fn prepare(
        &self,
        source_root: &std::path::Path,
        archive_path: &std::path::Path,
    ) -> Result<PreparedModuleSourceArchive, ModuleAuthoringBuildError> {
        let receipt = SourceArchiveBuilder::new(self.limits).write(source_root, archive_path)?;
        Ok(PreparedModuleSourceArchive::from_verified_archive(
            archive_path.to_path_buf(),
            receipt.source_digest,
        ))
    }

    /// Materializes reviewed data-only files under the same fixed profile used
    /// by owner archive preparation and source-CAS publication.
    pub fn materialize(
        &self,
        files: &[SourceTreeFile],
        destination: &std::path::Path,
    ) -> Result<(), ModuleAuthoringBuildError> {
        SourceTreeMaterializer::new(self.limits).write(files, destination)?;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleAuthoringBuildSubmission {
    pub request_id: Uuid,
    pub build_created: bool,
    pub source_created: bool,
    pub source_reference: String,
    pub source_digest: String,
    pub archive_bytes: u64,
    pub source_bytes: u64,
    pub entries: u32,
}

#[async_trait]
pub trait ModuleAuthoringBuildControl: Send + Sync {
    async fn submit_build(
        &self,
        command: ModuleAuthoringBuildCommand,
        archive: PreparedModuleSourceArchive,
    ) -> Result<ModuleAuthoringBuildSubmission, ModuleAuthoringBuildError>;
}

#[derive(Clone)]
pub struct SharedModuleAuthoringBuildControl(pub Arc<dyn ModuleAuthoringBuildControl>);

impl ModuleAuthoringBuildCommand {
    pub fn validate(&self) -> Result<(), ModuleAuthoringBuildError> {
        self.context
            .validate()
            .map_err(|_| ModuleAuthoringBuildError::InvalidCommand)?;
        if !matches!(self.context.tenant_id, Some(tenant_id) if !tenant_id.is_nil())
            || self.project_id.trim().is_empty()
            || self.project_id.len() > 256
            || self.project_id.contains(char::is_control)
            || !is_valid_module_slug(&self.expected_module_slug)
            || Version::parse(&self.expected_version).is_err()
            || Version::parse(&self.rust_toolchain).is_err()
            || Version::parse(&self.sdk_version).is_err()
            || Version::parse(&self.template_version).is_err()
            || !is_sha256_digest(&self.source_digest)
            || !is_sha256_digest(&self.dependency_lock_digest)
            || crate::validate_build_scenario(&self.scenario).is_err()
            || !crate::valid_parent_release_lineage(
                &self.parent_release,
                &self.expected_module_slug,
                &self.expected_version,
                &self.source_digest,
            )
        {
            return Err(ModuleAuthoringBuildError::InvalidCommand);
        }
        Ok(())
    }
}

pub fn deterministic_request_id(
    command: &ModuleAuthoringBuildCommand,
) -> Result<Uuid, ModuleAuthoringBuildError> {
    #[derive(Serialize)]
    struct RequestIdentity<'a> {
        actor_id: Uuid,
        tenant_id: Option<Uuid>,
        idempotency_key: Uuid,
        project_id: &'a str,
        source_digest: &'a str,
        scenario: &'a ModuleBuildScenario,
        expected_module_slug: &'a str,
        expected_version: &'a str,
        parent_release: &'a Option<ArtifactReleaseRef>,
        rust_toolchain: &'a str,
        sdk_version: &'a str,
        template_version: &'a str,
        dependency_lock_digest: &'a str,
    }

    // Trace and correlation identify one delivery attempt, not the build
    // being requested. The actor, tenant, and idempotency key remain in the
    // deterministic identity because they are the durable replay scope.
    let encoded = serde_json::to_vec(&RequestIdentity {
        actor_id: command.context.actor_id,
        tenant_id: command.context.tenant_id,
        idempotency_key: command.context.idempotency_key,
        project_id: &command.project_id,
        source_digest: &command.source_digest,
        scenario: &command.scenario,
        expected_module_slug: &command.expected_module_slug,
        expected_version: &command.expected_version,
        parent_release: &command.parent_release,
        rust_toolchain: &command.rust_toolchain,
        sdk_version: &command.sdk_version,
        template_version: &command.template_version,
        dependency_lock_digest: &command.dependency_lock_digest,
    })
    .map_err(|error| ModuleAuthoringBuildError::Encoding(error.to_string()))?;
    let digest = Sha256::digest(
        [
            b"rustok.module.authoring-build.request\0".as_slice(),
            encoded.as_slice(),
        ]
        .concat(),
    );
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(Uuid::from_bytes(bytes))
}

#[derive(Debug, Error)]
pub enum ModuleAuthoringBuildError {
    #[error("module authoring build command is invalid")]
    InvalidCommand,
    #[error("module authoring build command encoding failed: {0}")]
    Encoding(String),
    #[error("module source CAS operation failed: {0}")]
    Source(#[from] CasArchiveError),
    #[error("module source archive preparation failed: {0}")]
    SourceArchive(#[from] SourceArchiveError),
    #[error("module source tree materialization failed: {0}")]
    SourceTree(#[from] SourceTreeError),
    #[error("module source CAS task failed: {0}")]
    SourceTask(String),
    #[error("module build submission failed: {0}")]
    Build(#[from] crate::ModuleBuildProtocolError),
}

impl ModuleAuthoringBuildSubmission {
    /// The deterministic request identity binds every immutable reviewed build
    /// term, actor, tenant and idempotency key. Delivery trace is not identity.
    pub fn matches_command(&self, command: &ModuleAuthoringBuildCommand) -> bool {
        command.validate().is_ok()
            && deterministic_request_id(command).is_ok_and(|id| id == self.request_id)
            && self.source_digest == command.source_digest
            && self.source_reference == format!("cas://{}", command.source_digest)
            && (1..=MODULE_AUTHORING_BUILD_MAX_ARCHIVE_BYTES).contains(&self.archive_bytes)
            && self.source_bytes <= MODULE_AUTHORING_BUILD_MAX_SOURCE_BYTES
            && (1..=MODULE_AUTHORING_BUILD_MAX_SOURCE_ENTRIES).contains(&self.entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn build_receipt_matches_only_exact_command_and_canonical_archive() {
        let digest = format!("sha256:{}", "a".repeat(64));
        let mut command = ModuleAuthoringBuildCommand {
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: Some(Uuid::new_v4()),
                trace_id: "build".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            project_id: "candidate".into(),
            source_digest: digest.clone(),
            scenario: ModuleBuildScenario {
                source_path: crate::MODULE_BUILD_SANDBOX_SCENARIO_PATH.into(),
                digest: digest.clone(),
            },
            expected_module_slug: "tax_rule".into(),
            expected_version: "2.0.0".into(),
            parent_release: None,
            rust_toolchain: "1.90.0".into(),
            sdk_version: "0.1.0".into(),
            template_version: "0.1.0".into(),
            dependency_lock_digest: digest.clone(),
        };
        let mut receipt = ModuleAuthoringBuildSubmission {
            request_id: deterministic_request_id(&command).unwrap(),
            build_created: true,
            source_created: true,
            source_reference: format!("cas://{digest}"),
            source_digest: digest,
            archive_bytes: 128,
            source_bytes: 64,
            entries: 2,
        };
        assert!(receipt.matches_command(&command));
        command.context.trace_id = "retry".into();
        command.context.correlation_id = Uuid::new_v4();
        assert!(receipt.matches_command(&command));
        let key = command.context.idempotency_key;
        command.context.idempotency_key = Uuid::new_v4();
        assert!(!receipt.matches_command(&command));
        command.context.idempotency_key = key;
        receipt.source_reference = "cas://foreign".into();
        assert!(!receipt.matches_command(&command));
        receipt.source_reference = format!("cas://{}", command.source_digest);
        receipt.archive_bytes = MODULE_AUTHORING_BUILD_MAX_ARCHIVE_BYTES + 1;
        assert!(!receipt.matches_command(&command));
    }
}

impl ModuleBuildRequest {
    /// Read-only projection of an authoring request for exact consumer receipt
    /// validation. No owner queue or worker call can be constructed here.
    pub fn authoring_command(&self) -> ModuleAuthoringBuildCommand {
        ModuleAuthoringBuildCommand {
            context: self.context.clone(),
            project_id: self.project_id.clone(),
            source_digest: self.source.digest.clone(),
            scenario: self.scenario.clone(),
            expected_module_slug: self.expected_module_slug.clone(),
            expected_version: self.expected_version.clone(),
            parent_release: self.parent_release.clone(),
            rust_toolchain: self.toolchain.rust_toolchain.clone(),
            sdk_version: self.authoring.sdk_version.clone(),
            template_version: self.authoring.template_version.clone(),
            dependency_lock_digest: self.dependency_policy.lock_digest.clone(),
        }
    }
}
