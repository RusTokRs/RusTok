use crate::interaction_providers::HostFormProviderEndpoints;
use crate::render_runtime_scenario_matrix_with_providers;
use fly::{FlyResult, GrapesJsCodec};
use rustok_page_builder_ports::scenario::{
    PageBuilderRuntimeScenarioRenderRequest, PageBuilderRuntimeScenarioRenderResponse,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct PageBuilderRuntimeScenarioRenderer;

impl PageBuilderRuntimeScenarioRenderer {
    pub fn render(
        &self,
        request: PageBuilderRuntimeScenarioRenderRequest,
    ) -> FlyResult<PageBuilderRuntimeScenarioRenderResponse> {
        let document = GrapesJsCodec::decode_value(request.project_data)?;
        Ok(PageBuilderRuntimeScenarioRenderResponse {
            matrix: render_runtime_scenario_matrix_with_providers(
                &document,
                &request.selection,
                &request.policy,
                &request.scenarios,
                Some(&HostFormProviderEndpoints),
            ),
        })
    }
}

pub fn render_page_builder_runtime_scenarios(
    request: PageBuilderRuntimeScenarioRenderRequest,
) -> FlyResult<PageBuilderRuntimeScenarioRenderResponse> {
    PageBuilderRuntimeScenarioRenderer.render(request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly::{PageSelection, RenderPolicy};
    use rustok_page_builder_ports::scenario::RuntimeContextScenario;
    use serde_json::json;

    #[test]
    fn consumer_can_render_runtime_scenario_matrix() {
        let response =
            render_page_builder_runtime_scenarios(PageBuilderRuntimeScenarioRenderRequest {
                project_data: json!({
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
                }),
                selection: PageSelection::Id("home".to_string()),
                policy: RenderPolicy::default(),
                scenarios: vec![
                    RuntimeContextScenario::new(
                        "one",
                        "One",
                        json!({ "page": { "title": "First" } }),
                    ),
                    RuntimeContextScenario::new(
                        "two",
                        "Two",
                        json!({ "page": { "title": "Second" } }),
                    ),
                ],
            })
            .expect("scenario render response");
        assert_eq!(response.matrix.rendered_count, 2);
        assert_eq!(response.matrix.unique_html_outputs, 2);
        assert!(response.matrix.is_renderable());
    }
}
