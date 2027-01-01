//! Portable identities and errors used by the selected authoring build port.
use crate::ArtifactReleaseRef;
use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;
pub const MAX_BUILD_REFERENCE_BYTES: usize = 512;

pub fn is_sha256_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// Canonical source-tree-relative scenario used by reviewed Rust Component
/// evolution candidates. The bytes remain in the source archive; the owner
/// carries this path and the scenario's canonical digest to the worker.
pub const MODULE_BUILD_SANDBOX_SCENARIO_PATH: &str = "tests/sandbox-scenario.json";

/// Immutable local scenario identity. The scenario bytes remain in the source
/// archive; only its safe relative path and canonical digest cross the worker
/// boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBuildScenario {
    pub source_path: String,
    pub digest: String,
}

pub fn valid_parent_release_lineage(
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

pub fn validate_build_scenario(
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
        || !is_sha256_digest(&scenario.digest)
    {
        return Err(ModuleBuildProtocolError::InvalidRequest);
    }
    Ok(())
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
