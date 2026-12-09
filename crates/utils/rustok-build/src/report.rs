//! Result contract for build execution.

use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
pub struct BuildExecutionReport {
    pub build_id: Uuid,
    pub status: String,
    pub cargo_command: String,
    pub admin_command: Option<String>,
    pub storefront_command: Option<String>,
    /// A successful local compilation can hand off its immutable inputs, not
    /// attest to assets, readiness, or authority to activate a release.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub candidate_handoff: Option<BuildCandidateHandoff>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildCandidateHandoff {
    pub build_id: Uuid,
    pub contract: &'static str,
    pub request_hash: String,
    pub binding: crate::BuildCandidateBinding,
}

/// The exact TOML used as a release builder input. The metadata is returned
/// separately so a terminal report never exposes the manifest contents.
#[derive(Clone)]
pub struct BuildCandidateReleaseInput {
    handoff: BuildCandidateHandoff,
    manifest_sha256: String,
    manifest_toml: String,
    execution_plan: crate::BuildExecutionPlan,
}

impl BuildCandidateReleaseInput {
    pub(crate) fn new(
        handoff: BuildCandidateHandoff,
        manifest_toml: String,
        execution_plan: crate::BuildExecutionPlan,
    ) -> Self {
        use sha2::{Digest, Sha256};
        Self {
            handoff,
            manifest_sha256: hex::encode(Sha256::digest(manifest_toml.as_bytes())),
            manifest_toml,
            execution_plan,
        }
    }

    pub fn handoff(&self) -> &BuildCandidateHandoff {
        &self.handoff
    }

    pub fn manifest_sha256(&self) -> &str {
        &self.manifest_sha256
    }

    pub fn execution_plan(&self) -> &crate::BuildExecutionPlan {
        &self.execution_plan
    }

    pub fn manifest_bytes(&self) -> &[u8] {
        self.manifest_toml.as_bytes()
    }
}
