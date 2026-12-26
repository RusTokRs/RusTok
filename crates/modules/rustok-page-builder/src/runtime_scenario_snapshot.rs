use crate::capture_runtime_scenario_snapshot_with_providers;
use crate::interaction_providers::HostFormProviderEndpoints;
use fly::{FlyResult, GrapesJsCodec};
use rustok_page_builder_ports::scenario::diff_runtime_scenario_render_snapshots;
use rustok_page_builder_ports::scenario::{
    PageBuilderRuntimeScenarioDiffRequest, PageBuilderRuntimeScenarioDiffResponse,
    PageBuilderRuntimeScenarioProjectDiffRequest, PageBuilderRuntimeScenarioSnapshotRequest,
    PageBuilderRuntimeScenarioSnapshotResponse,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct PageBuilderRuntimeScenarioRegressionInspector;

impl PageBuilderRuntimeScenarioRegressionInspector {
    pub fn snapshot(
        &self,
        request: PageBuilderRuntimeScenarioSnapshotRequest,
    ) -> FlyResult<PageBuilderRuntimeScenarioSnapshotResponse> {
        let document = GrapesJsCodec::decode_value(request.project_data)?;
        Ok(PageBuilderRuntimeScenarioSnapshotResponse {
            snapshot: capture_runtime_scenario_snapshot_with_providers(
                &document,
                &request.selection,
                &request.policy,
                &request.scenarios,
                &HostFormProviderEndpoints,
            ),
        })
    }

    pub fn diff(
        &self,
        request: PageBuilderRuntimeScenarioDiffRequest,
    ) -> PageBuilderRuntimeScenarioDiffResponse {
        PageBuilderRuntimeScenarioDiffResponse {
            diff: diff_runtime_scenario_render_snapshots(&request.previous, &request.next),
        }
    }

    pub fn diff_project(
        &self,
        request: PageBuilderRuntimeScenarioProjectDiffRequest,
    ) -> FlyResult<PageBuilderRuntimeScenarioDiffResponse> {
        let document = GrapesJsCodec::decode_value(request.project_data)?;
        let next = capture_runtime_scenario_snapshot_with_providers(
            &document,
            &request.selection,
            &request.policy,
            &request.scenarios,
            &HostFormProviderEndpoints,
        );
        Ok(PageBuilderRuntimeScenarioDiffResponse {
            diff: diff_runtime_scenario_render_snapshots(&request.previous, &next),
        })
    }
}

pub fn snapshot_page_builder_runtime_scenarios(
    request: PageBuilderRuntimeScenarioSnapshotRequest,
) -> FlyResult<PageBuilderRuntimeScenarioSnapshotResponse> {
    PageBuilderRuntimeScenarioRegressionInspector.snapshot(request)
}

pub fn diff_page_builder_runtime_scenario_snapshots(
    request: PageBuilderRuntimeScenarioDiffRequest,
) -> PageBuilderRuntimeScenarioDiffResponse {
    PageBuilderRuntimeScenarioRegressionInspector.diff(request)
}

pub fn diff_page_builder_runtime_scenario_project(
    request: PageBuilderRuntimeScenarioProjectDiffRequest,
) -> FlyResult<PageBuilderRuntimeScenarioDiffResponse> {
    PageBuilderRuntimeScenarioRegressionInspector.diff_project(request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly::{PageSelection, RenderPolicy};
    use rustok_page_builder_ports::scenario::{
        RuntimeContextScenario, RuntimeScenarioRegressionStatus,
    };
    use serde_json::{Value, json};

    fn project_data() -> Value {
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

    fn scenarios(title: &str) -> Vec<RuntimeContextScenario> {
        vec![RuntimeContextScenario::new(
            "default",
            "Default",
            json!({ "page": { "title": title } }),
        )]
    }

    #[test]
    fn consumer_can_snapshot_and_diff_scenario_outputs() {
        let previous =
            snapshot_page_builder_runtime_scenarios(PageBuilderRuntimeScenarioSnapshotRequest {
                project_data: project_data(),
                selection: PageSelection::First,
                policy: RenderPolicy::default(),
                scenarios: scenarios("Welcome"),
            })
            .expect("previous snapshot")
            .snapshot;
        let response = diff_page_builder_runtime_scenario_project(
            PageBuilderRuntimeScenarioProjectDiffRequest {
                previous,
                project_data: project_data(),
                selection: PageSelection::First,
                policy: RenderPolicy::default(),
                scenarios: scenarios("Changed"),
            },
        )
        .expect("diff response");
        assert_eq!(
            response.diff.status,
            RuntimeScenarioRegressionStatus::RequiresReview
        );
        assert!(!response.diff.changes.is_empty());
    }

    #[test]
    fn snapshot_response_roundtrips() {
        let response =
            snapshot_page_builder_runtime_scenarios(PageBuilderRuntimeScenarioSnapshotRequest {
                project_data: project_data(),
                selection: PageSelection::First,
                policy: RenderPolicy::default(),
                scenarios: scenarios("Welcome"),
            })
            .expect("snapshot response");
        let value = serde_json::to_value(&response).expect("serialize response");
        let decoded: PageBuilderRuntimeScenarioSnapshotResponse =
            serde_json::from_value(value).expect("deserialize response");
        assert_eq!(decoded, response);
    }
}
