//! Trusted native computation selection, independent of Pages-owned baseline persistence.
use std::sync::Arc;

use rustok_api::HostRuntimeContext;
use rustok_core::error::{ErrorKind, RichError};
use rustok_page_builder_ports::scenario::{
    PageBuilderRuntimeScenarioReleasePort, PageBuilderRuntimeScenarioReleaseRequest,
    RuntimeScenarioReleaseBaseline, RuntimeScenarioReleaseEvaluation, RuntimeScenarioReleasePolicy,
};
use serde_json::Value;

use crate::error::{PAGE_BUILDER_SCENARIO_EVALUATOR_UNAVAILABLE, PagesError, PagesResult};

pub(super) type SelectedScenarioRelease = Arc<dyn PageBuilderRuntimeScenarioReleasePort>;

pub(super) fn selected_scenario_release(
    host: Option<&HostRuntimeContext>,
) -> Option<SelectedScenarioRelease> {
    host.and_then(|host| {
        host.shared_get::<Option<SelectedScenarioRelease>>()
            .unwrap_or_else(|| host.shared_get::<SelectedScenarioRelease>())
    })
}

pub(super) fn evaluate_scenario_release(
    evaluator: Option<&dyn PageBuilderRuntimeScenarioReleasePort>,
    project_data: Value,
    baseline: RuntimeScenarioReleaseBaseline,
) -> PagesResult<RuntimeScenarioReleaseEvaluation> {
    let evaluator = evaluator.ok_or_else(|| {
        PagesError::Rich(Box::new(
            RichError::new(
                ErrorKind::ExternalService,
                "Page Builder scenario evaluator is unavailable",
            )
            .with_error_code(PAGE_BUILDER_SCENARIO_EVALUATOR_UNAVAILABLE),
        ))
    })?;
    evaluator
        .evaluate(PageBuilderRuntimeScenarioReleaseRequest {
            project_data,
            baseline: Some(baseline),
            policy: RuntimeScenarioReleasePolicy::block_broken(),
        })
        .map(|response| response.evaluation)
        .map_err(|error| PagesError::validation(error.to_string()))
}
