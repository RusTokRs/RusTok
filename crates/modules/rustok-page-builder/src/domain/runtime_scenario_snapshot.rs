use crate::{render_runtime_scenario_matrix, render_runtime_scenario_matrix_with_providers};
use fly::{FormProviderEndpointResolver, PageSelection, ProjectDocument, RenderPolicy};
use rustok_page_builder_ports::scenario::{RuntimeContextScenario, RuntimeScenarioRenderSnapshot};

pub fn capture_runtime_scenario_snapshot(
    document: &ProjectDocument,
    selection: &PageSelection,
    policy: &RenderPolicy,
    scenarios: &[RuntimeContextScenario],
) -> RuntimeScenarioRenderSnapshot {
    RuntimeScenarioRenderSnapshot::from_matrix(
        selection.clone(),
        policy.clone(),
        render_runtime_scenario_matrix(document, selection, policy, scenarios),
    )
}

/// Capture variant for hosts that serve provider form endpoints.
pub fn capture_runtime_scenario_snapshot_with_providers(
    document: &ProjectDocument,
    selection: &PageSelection,
    policy: &RenderPolicy,
    scenarios: &[RuntimeContextScenario],
    providers: &dyn FormProviderEndpointResolver,
) -> RuntimeScenarioRenderSnapshot {
    RuntimeScenarioRenderSnapshot::from_matrix(
        selection.clone(),
        policy.clone(),
        render_runtime_scenario_matrix_with_providers(
            document,
            selection,
            policy,
            scenarios,
            Some(providers),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly::GrapesJsCodec;
    use rustok_page_builder_ports::scenario::{
        RuntimeScenarioRegressionStatus, RuntimeScenarioRenderChange,
        diff_runtime_scenario_render_snapshots,
    };
    use serde_json::json;

    fn document() -> ProjectDocument {
        GrapesJsCodec::decode_value(json!({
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
        }))
        .expect("document")
    }

    fn scenario(title: &str) -> Vec<RuntimeContextScenario> {
        vec![RuntimeContextScenario::new(
            "default",
            "Default",
            json!({ "page": { "title": title } }),
        )]
    }

    #[test]
    fn snapshot_hash_matches_its_contents_and_detects_edits() {
        let mut snapshot = capture_runtime_scenario_snapshot(
            &document(),
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenario("Welcome"),
        );
        assert_eq!(snapshot.snapshot_hash.len(), 16);
        assert!(snapshot.has_valid_hash());

        // Any edit to the covered fields invalidates the fingerprint, including another format.
        snapshot.cases[0].scenario_label = "Renamed".to_string();
        assert!(!snapshot.has_valid_hash());
        snapshot.snapshot_hash = fly::ProjectHash::from_bytes(
            &serde_json::to_vec(&(
                &snapshot.format,
                &snapshot.selection,
                &snapshot.policy,
                &snapshot.cases,
                &snapshot.matrix_diagnostics,
            ))
            .expect("canonical snapshot payload"),
        )
        .hex();
        assert!(snapshot.has_valid_hash());

        snapshot.snapshot_hash = String::new();
        assert!(!snapshot.has_valid_hash());
    }

    #[test]
    fn identical_snapshots_are_stable() {
        let snapshot = capture_runtime_scenario_snapshot(
            &document(),
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenario("Welcome"),
        );
        let diff = diff_runtime_scenario_render_snapshots(&snapshot, &snapshot);
        assert_eq!(diff.status, RuntimeScenarioRegressionStatus::Stable);
        assert!(diff.changes.is_empty());
    }

    #[test]
    fn html_drift_requires_review() {
        let previous = capture_runtime_scenario_snapshot(
            &document(),
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenario("Welcome"),
        );
        let next = capture_runtime_scenario_snapshot(
            &document(),
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenario("Changed"),
        );
        let diff = diff_runtime_scenario_render_snapshots(&previous, &next);
        assert_eq!(diff.status, RuntimeScenarioRegressionStatus::RequiresReview);
        assert!(
            diff.changes
                .iter()
                .any(|change| matches!(change, RuntimeScenarioRenderChange::HtmlChanged { .. }))
        );
    }

    #[test]
    fn removing_a_scenario_is_breaking() {
        let previous = capture_runtime_scenario_snapshot(
            &document(),
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenario("Welcome"),
        );
        let next = capture_runtime_scenario_snapshot(
            &document(),
            &PageSelection::First,
            &RenderPolicy::default(),
            &[],
        );
        let diff = diff_runtime_scenario_render_snapshots(&previous, &next);
        assert_eq!(diff.status, RuntimeScenarioRegressionStatus::Broken);
    }
}
