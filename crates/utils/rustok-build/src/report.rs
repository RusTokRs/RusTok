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
