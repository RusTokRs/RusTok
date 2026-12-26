//! Portable scenario evidence, integrity, release policy and contextual persistence contract.
//! Actual project rendering, provider resolution and publication authority remain owner-native.
mod api;
mod context;
mod release;
mod render;
mod snapshot;

pub use api::{
    PAGE_BUILDER_SCENARIO_REGRESSION_BLOCKED_ERROR_CODE, PageBuilderRuntimeScenarioDiffRequest,
    PageBuilderRuntimeScenarioDiffResponse, PageBuilderRuntimeScenarioProjectDiffRequest,
    PageBuilderRuntimeScenarioReleasePort, PageBuilderRuntimeScenarioReleaseRequest,
    PageBuilderRuntimeScenarioReleaseResponse, PageBuilderRuntimeScenarioRenderRequest,
    PageBuilderRuntimeScenarioRenderResponse, PageBuilderRuntimeScenarioSnapshotRequest,
    PageBuilderRuntimeScenarioSnapshotResponse, PageBuilderScenarioBaselineChange,
    PageBuilderScenarioBaselineStore,
};
pub use context::RuntimeContextScenario;
pub use release::{
    FLY_RUNTIME_SCENARIO_RELEASE_BASELINE, RuntimeScenarioReleaseBaseline,
    RuntimeScenarioReleaseEvaluation, RuntimeScenarioReleaseMode, RuntimeScenarioReleasePolicy,
    RuntimeScenarioReleaseStatus, evaluate_runtime_scenario_release_with,
};
pub use render::{RuntimeScenarioRenderCase, RuntimeScenarioRenderMatrix};
pub use snapshot::{
    FLY_RUNTIME_SCENARIO_RENDER_SNAPSHOT, RuntimeScenarioRegressionStatus,
    RuntimeScenarioRenderChange, RuntimeScenarioRenderChangeImpact, RuntimeScenarioRenderDiff,
    RuntimeScenarioRenderSnapshot, RuntimeScenarioRenderSnapshotCase,
    diff_runtime_scenario_render_snapshots,
};
