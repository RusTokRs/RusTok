use crate::evaluate_runtime_scenario_release;
use fly::{FlyResult, GrapesJsCodec};
use rustok_page_builder_ports::scenario::{
    PageBuilderRuntimeScenarioReleaseRequest, PageBuilderRuntimeScenarioReleaseResponse,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct PageBuilderRuntimeScenarioReleaseInspector;

impl PageBuilderRuntimeScenarioReleaseInspector {
    pub fn evaluate(
        &self,
        request: PageBuilderRuntimeScenarioReleaseRequest,
    ) -> FlyResult<PageBuilderRuntimeScenarioReleaseResponse> {
        let document = GrapesJsCodec::decode_value(request.project_data)?;
        Ok(PageBuilderRuntimeScenarioReleaseResponse {
            evaluation: evaluate_runtime_scenario_release(
                &document,
                request.baseline.as_ref(),
                request.policy,
            ),
        })
    }
}

pub fn evaluate_page_builder_runtime_scenario_release(
    request: PageBuilderRuntimeScenarioReleaseRequest,
) -> FlyResult<PageBuilderRuntimeScenarioReleaseResponse> {
    PageBuilderRuntimeScenarioReleaseInspector.evaluate(request)
}

#[cfg(feature = "server")]
mod server {
    use async_trait::async_trait;
    use rustok_api::PortContext;
    use rustok_page_builder_ports::scenario::{
        PAGE_BUILDER_SCENARIO_REGRESSION_BLOCKED_ERROR_CODE, PageBuilderScenarioBaselineStore,
        RuntimeScenarioReleaseBaseline, RuntimeScenarioReleaseEvaluation,
    };
    use rustok_page_builder_ports::service::{PageBuilderServiceError, PageBuilderServiceResult};

    #[derive(Debug, Clone, Copy, Default)]
    pub struct NoopPageBuilderScenarioBaselineStore;

    #[async_trait]
    impl PageBuilderScenarioBaselineStore for NoopPageBuilderScenarioBaselineStore {
        async fn load_scenario_baseline(
            &self,
            _context: &PortContext,
            _page_id: &str,
        ) -> PageBuilderServiceResult<Option<RuntimeScenarioReleaseBaseline>> {
            Ok(None)
        }

        async fn save_scenario_baseline(
            &self,
            _context: &PortContext,
            _page_id: &str,
            _baseline: RuntimeScenarioReleaseBaseline,
        ) -> PageBuilderServiceResult<()> {
            Err(PageBuilderServiceError::Runtime(
                "scenario baseline persistence is not configured".to_string(),
            ))
        }
    }

    pub fn release_gate_error(
        evaluation: &RuntimeScenarioReleaseEvaluation,
    ) -> PageBuilderServiceError {
        let details = evaluation
            .blocking_diagnostics()
            .take(4)
            .map(|diagnostic| format!("{}: {}", diagnostic.code, diagnostic.message))
            .collect::<Vec<_>>();
        let message = if details.is_empty() {
            format!(
                "{PAGE_BUILDER_SCENARIO_REGRESSION_BLOCKED_ERROR_CODE}: runtime scenario release status {:?} is not allowed",
                evaluation.status
            )
        } else {
            format!(
                "{PAGE_BUILDER_SCENARIO_REGRESSION_BLOCKED_ERROR_CODE}: {}",
                details.join("; ")
            )
        };
        PageBuilderServiceError::Validation(message)
    }
}

#[cfg(feature = "server")]
pub use server::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture_runtime_scenario_baseline;
    use fly::{PageSelection, RenderPolicy};
    use rustok_page_builder_ports::scenario::{
        PageBuilderScenarioBaselineChange, RuntimeContextScenario, RuntimeScenarioReleasePolicy,
    };
    use serde_json::Value;
    use serde_json::json;

    fn project() -> Value {
        json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{ "id": "title", "type": "text" }]
                }
            }],
            "flyRuntimeBindings": [{
                "id": "title-content",
                "component_id": "title",
                "path": "page.title",
                "target": "field",
                "name": "content"
            }]
        })
    }

    #[test]
    fn consumer_can_evaluate_persisted_release_baseline() {
        let project_data = project();
        let document = GrapesJsCodec::decode_value(project_data.clone()).expect("document");
        let baseline = capture_runtime_scenario_baseline(
            "baseline-1",
            &document,
            &PageSelection::First,
            &RenderPolicy::default(),
            &[RuntimeContextScenario::new(
                "default",
                "Default",
                json!({ "page": { "title": "Welcome" } }),
            )],
        );
        let response = evaluate_page_builder_runtime_scenario_release(
            PageBuilderRuntimeScenarioReleaseRequest {
                project_data,
                baseline: Some(baseline),
                policy: RuntimeScenarioReleasePolicy::require_stable(),
            },
        )
        .expect("release response");
        assert!(response.evaluation.allowed);
    }

    #[test]
    fn baseline_change_carries_review_note_separately() {
        let document = GrapesJsCodec::decode_value(project()).expect("document");
        let baseline = capture_runtime_scenario_baseline(
            "baseline-1",
            &document,
            &PageSelection::First,
            &RenderPolicy::default(),
            &[],
        );
        let change = PageBuilderScenarioBaselineChange::save(
            baseline,
            Some("Reviewed visual update".to_string()),
        );
        assert_eq!(
            change.promotion_note.as_deref(),
            Some("Reviewed visual update")
        );
    }
}
