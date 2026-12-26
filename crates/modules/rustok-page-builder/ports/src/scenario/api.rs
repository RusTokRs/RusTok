use super::{
    RuntimeContextScenario, RuntimeScenarioReleaseBaseline, RuntimeScenarioReleaseEvaluation,
    RuntimeScenarioReleasePolicy, RuntimeScenarioRenderDiff, RuntimeScenarioRenderMatrix,
    RuntimeScenarioRenderSnapshot,
};
use crate::service::PageBuilderServiceResult;
use async_trait::async_trait;
use fly::{PageSelection, RenderPolicy};
use rustok_api::PortContext;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PAGE_BUILDER_SCENARIO_REGRESSION_BLOCKED_ERROR_CODE: &str = "SCENARIO_REGRESSION_BLOCKED";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderScenarioBaselineChange {
    pub baseline: Option<RuntimeScenarioReleaseBaseline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promotion_note: Option<String>,
}

impl PageBuilderScenarioBaselineChange {
    pub fn save(baseline: RuntimeScenarioReleaseBaseline, promotion_note: Option<String>) -> Self {
        Self {
            baseline: Some(baseline),
            promotion_note,
        }
    }

    pub fn clear(promotion_note: Option<String>) -> Self {
        Self {
            baseline: None,
            promotion_note,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeScenarioReleaseRequest {
    pub project_data: Value,
    #[serde(default)]
    pub baseline: Option<RuntimeScenarioReleaseBaseline>,
    #[serde(default)]
    pub policy: RuntimeScenarioReleasePolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeScenarioReleaseResponse {
    pub evaluation: RuntimeScenarioReleaseEvaluation,
}

/// Trusted local scenario evaluator. Must evaluate the exact supplied candidate
/// and baseline using the canonical release policy. Cannot load/promote a baseline,
/// authorize publication, or write any state; those operations belong to the owner.
pub trait PageBuilderRuntimeScenarioReleasePort: Send + Sync {
    fn evaluate(
        &self,
        request: PageBuilderRuntimeScenarioReleaseRequest,
    ) -> fly::FlyResult<PageBuilderRuntimeScenarioReleaseResponse>;
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeScenarioRenderRequest {
    pub project_data: Value,
    pub selection: PageSelection,
    #[serde(default)]
    pub policy: RenderPolicy,
    #[serde(default)]
    pub scenarios: Vec<RuntimeContextScenario>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeScenarioRenderResponse {
    pub matrix: RuntimeScenarioRenderMatrix,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeScenarioSnapshotRequest {
    pub project_data: Value,
    pub selection: PageSelection,
    #[serde(default)]
    pub policy: RenderPolicy,
    #[serde(default)]
    pub scenarios: Vec<RuntimeContextScenario>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeScenarioSnapshotResponse {
    pub snapshot: RuntimeScenarioRenderSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeScenarioDiffRequest {
    pub previous: RuntimeScenarioRenderSnapshot,
    pub next: RuntimeScenarioRenderSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeScenarioProjectDiffRequest {
    pub previous: RuntimeScenarioRenderSnapshot,
    pub project_data: Value,
    pub selection: PageSelection,
    #[serde(default)]
    pub policy: RenderPolicy,
    #[serde(default)]
    pub scenarios: Vec<RuntimeContextScenario>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeScenarioDiffResponse {
    pub diff: RuntimeScenarioRenderDiff,
}

#[async_trait]
pub trait PageBuilderScenarioBaselineStore: Send + Sync {
    async fn load_scenario_baseline(
        &self,
        context: &PortContext,
        page_id: &str,
    ) -> PageBuilderServiceResult<Option<RuntimeScenarioReleaseBaseline>>;

    async fn save_scenario_baseline(
        &self,
        context: &PortContext,
        page_id: &str,
        baseline: RuntimeScenarioReleaseBaseline,
    ) -> PageBuilderServiceResult<()>;
}
