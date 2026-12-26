//! Immutable materialization identity and verification of already-rendered artifacts.
//! Capturing candidates and executing the renderer remain the native owner's responsibility.
use crate::dto::PageBuilderPreviewRuntime;
use crate::landing_artifact::{LandingProjectError, StaticLandingArtifact};
use crate::scenario::RuntimeScenarioRenderSnapshot;
use fly::{PageSelection, ProjectHash};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PAGE_BUILDER_STATIC_MATERIALIZATION_FORMAT: &str =
    "page_builder_static_runtime_materialization_v1";
const DEFAULT_STATIC_RUNTIME_SCENARIO_ID: &str = "page_builder_static_default";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageBuilderStaticLandingMaterializationIdentity {
    pub format: String,
    pub runtime_context_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_scenario_id: Option<String>,
    pub runtime_snapshot_hash: String,
    pub static_build_hash: String,
    pub static_artifact_hash: String,
    pub materialization_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderMaterializedStaticLandingArtifact {
    pub identity: PageBuilderStaticLandingMaterializationIdentity,
    pub runtime_snapshots: Vec<RuntimeScenarioRenderSnapshot>,
    pub artifact: StaticLandingArtifact,
}

impl PageBuilderMaterializedStaticLandingArtifact {
    /// Bind already captured snapshots and native-rendered bytes to the exact canonical context.
    /// This evidence is independently checkable but does not authorize publication.
    pub fn from_capture(
        runtime: PageBuilderPreviewRuntime,
        runtime_snapshots: Vec<RuntimeScenarioRenderSnapshot>,
        artifact: StaticLandingArtifact,
    ) -> Result<Self, PageBuilderStaticLandingMaterializationError> {
        runtime.validate().map_err(|error| {
            PageBuilderStaticLandingMaterializationError::RuntimeContract(error.to_string())
        })?;
        let runtime_context_hash = stable_hash(&runtime.context)?;
        let runtime_snapshot_hash = stable_hash(&runtime_snapshots)?;
        let static_build_hash = artifact.identity.build_hash.clone();
        let static_artifact_hash = artifact.artifact_hash.clone();
        let materialization_hash = materialization_hash(
            &runtime_context_hash,
            runtime.scenario_id.as_deref(),
            &runtime_snapshot_hash,
            &static_build_hash,
            &static_artifact_hash,
        )?;
        let result = Self {
            identity: PageBuilderStaticLandingMaterializationIdentity {
                format: PAGE_BUILDER_STATIC_MATERIALIZATION_FORMAT.to_string(),
                runtime_context_hash,
                runtime_scenario_id: runtime.scenario_id,
                runtime_snapshot_hash,
                static_build_hash,
                static_artifact_hash,
                materialization_hash,
            },
            runtime_snapshots,
            artifact,
        };
        result.verify_integrity()?;
        Ok(result)
    }

    pub fn verify_integrity(&self) -> Result<(), PageBuilderStaticLandingMaterializationError> {
        self.artifact.verify_integrity().map_err(|error| {
            PageBuilderStaticLandingMaterializationError::Integrity(error.to_string())
        })?;
        if self.identity.format != PAGE_BUILDER_STATIC_MATERIALIZATION_FORMAT {
            return Err(PageBuilderStaticLandingMaterializationError::Integrity(
                "unsupported static runtime materialization format".to_string(),
            ));
        }
        if !is_sha256(&self.identity.runtime_context_hash)
            || !is_sha256(&self.identity.runtime_snapshot_hash)
            || !is_sha256(&self.identity.static_build_hash)
            || !is_sha256(&self.identity.static_artifact_hash)
            || !is_sha256(&self.identity.materialization_hash)
        {
            return Err(PageBuilderStaticLandingMaterializationError::Integrity(
                "static runtime materialization identity contains an invalid SHA-256 hash"
                    .to_string(),
            ));
        }
        if self.identity.static_build_hash != self.artifact.identity.build_hash
            || self.identity.static_artifact_hash != self.artifact.artifact_hash
        {
            return Err(PageBuilderStaticLandingMaterializationError::Integrity(
                "static runtime materialization identity does not match its Fly artifact"
                    .to_string(),
            ));
        }
        if self.runtime_snapshots.len() != self.artifact.pages.len() {
            return Err(PageBuilderStaticLandingMaterializationError::Integrity(
                "static runtime snapshot count does not match artifact pages".to_string(),
            ));
        }

        let expected_scenario_id =
            effective_scenario_id(self.identity.runtime_scenario_id.as_deref());
        for (page_index, (snapshot, page)) in self
            .runtime_snapshots
            .iter()
            .zip(self.artifact.pages.iter())
            .enumerate()
        {
            if !snapshot.is_valid_format() || !snapshot.is_renderable() {
                return Err(PageBuilderStaticLandingMaterializationError::Integrity(
                    format!("runtime snapshot for static page {page_index} is not renderable"),
                ));
            }
            if snapshot.selection != PageSelection::Index(page_index) || snapshot.cases.len() != 1 {
                return Err(PageBuilderStaticLandingMaterializationError::Integrity(
                    format!(
                        "runtime snapshot for static page {page_index} has an invalid selection or case count"
                    ),
                ));
            }
            let case = &snapshot.cases[0];
            let static_document_hash = ProjectHash::from_bytes(page.document_html.as_bytes()).hex();
            if case.scenario_id != expected_scenario_id
                || case.page_id != page.page_id
                || case.document_hash.as_deref() != Some(static_document_hash.as_str())
            {
                return Err(PageBuilderStaticLandingMaterializationError::Integrity(
                    format!(
                        "runtime snapshot for static page {page_index} does not match the materialized artifact"
                    ),
                ));
            }
        }

        let runtime_snapshot_hash = stable_hash(&self.runtime_snapshots)?;
        if runtime_snapshot_hash != self.identity.runtime_snapshot_hash {
            return Err(PageBuilderStaticLandingMaterializationError::Integrity(
                "static runtime snapshot hash mismatch".to_string(),
            ));
        }
        let materialization_hash = materialization_hash(
            &self.identity.runtime_context_hash,
            self.identity.runtime_scenario_id.as_deref(),
            &self.identity.runtime_snapshot_hash,
            &self.identity.static_build_hash,
            &self.identity.static_artifact_hash,
        )?;
        if materialization_hash != self.identity.materialization_hash {
            return Err(PageBuilderStaticLandingMaterializationError::Integrity(
                "static runtime materialization hash mismatch".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PageBuilderStaticLandingMaterializationError {
    #[error("invalid canonical preview runtime: {0}")]
    RuntimeContract(String),
    #[error("runtime materialization has blocking diagnostics: {codes:?}")]
    RuntimeDiagnostics { codes: Vec<String> },
    #[error(transparent)]
    Landing(#[from] LandingProjectError),
    #[error("static runtime materialization encoding failed: {0}")]
    Encode(String),
    #[error("static runtime materialization integrity failed: {0}")]
    Integrity(String),
}

pub fn effective_scenario_id(scenario_id: Option<&str>) -> String {
    scenario_id
        .unwrap_or(DEFAULT_STATIC_RUNTIME_SCENARIO_ID)
        .to_string()
}

fn materialization_hash(
    runtime_context_hash: &str,
    runtime_scenario_id: Option<&str>,
    runtime_snapshot_hash: &str,
    static_build_hash: &str,
    static_artifact_hash: &str,
) -> Result<String, PageBuilderStaticLandingMaterializationError> {
    stable_hash(&(
        PAGE_BUILDER_STATIC_MATERIALIZATION_FORMAT,
        runtime_context_hash,
        runtime_scenario_id,
        runtime_snapshot_hash,
        static_build_hash,
        static_artifact_hash,
    ))
}

fn stable_hash(
    value: &impl Serialize,
) -> Result<String, PageBuilderStaticLandingMaterializationError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| PageBuilderStaticLandingMaterializationError::Encode(error.to_string()))?;
    Ok(sha256_hex(&bytes))
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
