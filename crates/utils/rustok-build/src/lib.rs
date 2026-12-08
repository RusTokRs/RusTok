//! # RusToK Build Engine
//!
//! Platform-owned immutable build-plan and build-history contracts.

pub mod build;
mod candidate;
pub use candidate::BuildCandidateBinding;
pub mod control;
pub mod events;
pub mod execution;
pub mod executor;
pub mod module_manifest_contribution;
pub mod plan;
mod release_overlay;
pub mod report;
pub mod request;
pub mod service;
pub mod snapshot;

pub use build::{BuildStage, BuildStatus, DeploymentProfile};
pub use control::{BuildControl, SharedBuildControl};
pub use events::{
    BuildEvent, BuildEventPublicationContext, BuildEventPublisher, BuildEventScope,
    EventBusBuildEventPublisher, NoopBuildEventPublisher,
};
pub use execution::{BuildCommandSpec, build_manifest_snapshot_path, run_build_command};
pub use executor::BuildExecutionService;
pub use module_manifest_contribution::{
    ContributionRoleExport, NormalizedModuleContributionManifest,
    normalize_module_contribution_manifest,
};
pub use plan::{
    BuildExecutionPlan, BuildRuntimeMode, FrontendArtifactKind, FrontendBuildPlan,
    FrontendBuildTool, RoleBuildPlan, parse_execution_plan,
};
pub use release_overlay::{
    NativeCandidateOverlayBinding, NativeCandidateOverlayReceipt, load_native_candidate_overlay,
};
pub use report::{BuildCandidateHandoff, BuildCandidateReleaseInput, BuildExecutionReport};
pub use request::{BuildRequest, ModuleSpec};
pub use service::BuildService;
pub use snapshot::build_snapshot;

#[cfg(test)]
mod contract_tests;
