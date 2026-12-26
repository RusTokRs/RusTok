//! Fixed-policy, trusted native static landing computation. No persistence or publication authority.
use crate::dto::PageBuilderPreviewRuntime;
use crate::materialization::{
    PageBuilderMaterializedStaticLandingArtifact, PageBuilderStaticLandingMaterializationError,
};
use crate::publish_sanitization::{
    PageBuilderSanitizedStaticLandingProject, PageBuilderStaticLandingSanitizationError,
};
use serde_json::Value;

/// A build-selected native engine, not a remotely selectable authority. Implementations must
/// preserve the fixed policy/resource budgets, deterministic component identities and exact
/// artifact bytes. Envelope integrity alone is not source admission. The caller keeps all tenant,
/// publication, transaction, revision and receipt checks; immutable reads need no engine.
pub trait PageBuilderStaticLandingPort: Send + Sync {
    fn sanitize_static_landing_project(
        &self,
        project_data: &Value,
    ) -> Result<PageBuilderSanitizedStaticLandingProject, PageBuilderStaticLandingSanitizationError>;

    fn verify_sanitized_static_landing_project(
        &self,
        sanitized: &PageBuilderSanitizedStaticLandingProject,
    ) -> Result<(), PageBuilderStaticLandingSanitizationError>;

    fn compile_materialized_static_landing(
        &self,
        project_data: &Value,
        runtime: PageBuilderPreviewRuntime,
    ) -> Result<
        PageBuilderMaterializedStaticLandingArtifact,
        PageBuilderStaticLandingMaterializationError,
    >;
}
