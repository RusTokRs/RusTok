use crate::capture_runtime_scenario_snapshot;
use fly::{PageSelection, ProjectDocument, RenderPolicy};
use rustok_page_builder_ports::scenario::{
    RuntimeContextScenario, RuntimeScenarioReleaseBaseline, RuntimeScenarioReleaseEvaluation,
    RuntimeScenarioReleasePolicy, evaluate_runtime_scenario_release_with,
};

pub fn capture_runtime_scenario_baseline(
    baseline_id: impl Into<String>,
    document: &ProjectDocument,
    selection: &PageSelection,
    policy: &RenderPolicy,
    scenarios: &[RuntimeContextScenario],
) -> RuntimeScenarioReleaseBaseline {
    RuntimeScenarioReleaseBaseline::from_snapshot(
        baseline_id,
        document.hash().hex(),
        scenarios.to_vec(),
        capture_runtime_scenario_snapshot(document, selection, policy, scenarios),
    )
}

pub fn evaluate_runtime_scenario_release(
    document: &ProjectDocument,
    baseline: Option<&RuntimeScenarioReleaseBaseline>,
    policy: RuntimeScenarioReleasePolicy,
) -> RuntimeScenarioReleaseEvaluation {
    evaluate_runtime_scenario_release_with(baseline, policy, |baseline| {
        capture_runtime_scenario_snapshot(
            document,
            &baseline.snapshot.selection,
            &baseline.snapshot.policy,
            &baseline.scenarios,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly::{GrapesJsCodec, ProjectHash};
    use rustok_page_builder_ports::scenario::RuntimeScenarioReleaseStatus;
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

    fn scenarios(title: &str) -> Vec<RuntimeContextScenario> {
        vec![RuntimeContextScenario::new(
            "default",
            "Default",
            json!({ "page": { "title": title } }),
        )]
    }

    #[test]
    fn stable_candidate_passes_strict_gate() {
        let document = document();
        let baseline = capture_runtime_scenario_baseline(
            "release-1",
            &document,
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenarios("Welcome"),
        );
        assert!(baseline.is_valid());
        let evaluation = evaluate_runtime_scenario_release(
            &document,
            Some(&baseline),
            RuntimeScenarioReleasePolicy::require_stable(),
        );
        assert!(evaluation.allowed);
        assert_eq!(evaluation.status, RuntimeScenarioReleaseStatus::Stable);
    }

    #[test]
    fn visual_drift_passes_block_broken_but_not_strict_gate() {
        let document = document();
        let baseline = capture_runtime_scenario_baseline(
            "release-1",
            &document,
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenarios("Welcome"),
        );
        let mut changed = baseline.clone();
        changed.scenarios = scenarios("Changed");
        changed.snapshot = baseline.snapshot.clone();
        changed.baseline_hash = changed.computed_hash();

        let review = evaluate_runtime_scenario_release(
            &document,
            Some(&changed),
            RuntimeScenarioReleasePolicy::block_broken(),
        );
        assert!(review.allowed);
        assert_eq!(review.status, RuntimeScenarioReleaseStatus::RequiresReview);

        let strict = evaluate_runtime_scenario_release(
            &document,
            Some(&changed),
            RuntimeScenarioReleasePolicy::require_stable(),
        );
        assert!(!strict.allowed);
    }

    /// Rebuild the storage form Fly wrote before 2026-10-08: a bare FNV-1a 64 `baseline_hash`.
    fn legacy_form(baseline: &mut RuntimeScenarioReleaseBaseline) {
        let payload = serde_json::to_vec(&(
            &baseline.format,
            &baseline.baseline_id,
            &baseline.source_project_hash,
            &baseline.scenarios,
            &baseline.snapshot,
        ))
        .expect("canonical baseline payload");
        baseline.baseline_hash = ProjectHash::from_bytes(&payload).hex();
    }

    #[test]
    fn captured_baseline_hash_does_not_change_the_snapshot_fingerprint() {
        // The snapshot stays on `ProjectHash` on purpose: materialized artifacts require a rebuild
        // to reproduce the stored snapshots byte for byte.
        let baseline = capture_runtime_scenario_baseline(
            "release-1",
            &document(),
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenarios("Welcome"),
        );
        assert_eq!(baseline.snapshot.snapshot_hash.len(), 16);
        assert!(baseline.snapshot.has_valid_hash());
    }

    #[test]
    fn legacy_fnv_baseline_is_accepted_then_upgraded_in_place() {
        let document = document();
        let mut baseline = capture_runtime_scenario_baseline(
            "release-1",
            &document,
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenarios("Welcome"),
        );
        legacy_form(&mut baseline);
        assert!(baseline.has_legacy_hash());
        assert!(baseline.is_valid());

        // A baseline stored before the switch still releases; it is not retroactively rejected.
        let evaluation = evaluate_runtime_scenario_release(
            &document,
            Some(&baseline),
            RuntimeScenarioReleasePolicy::require_stable(),
        );
        assert!(evaluation.allowed);
        assert_eq!(evaluation.status, RuntimeScenarioReleaseStatus::Stable);

        assert!(baseline.upgrade_legacy_hash());
        assert!(!baseline.has_legacy_hash());
        assert!(baseline.is_valid());
        assert!(baseline.baseline_hash.starts_with("sha256:"));
        assert!(!baseline.upgrade_legacy_hash(), "upgrade is idempotent");
    }

    #[test]
    fn upgrade_does_not_repair_a_value_that_matches_no_recorded_content() {
        let mut baseline = capture_runtime_scenario_baseline(
            "release-1",
            &document(),
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenarios("Welcome"),
        );
        baseline.baseline_hash = "0000000000000000".to_string();
        assert!(!baseline.has_legacy_hash());
        assert!(!baseline.upgrade_legacy_hash());
        assert_eq!(baseline.baseline_hash, "0000000000000000");
        assert!(!baseline.is_valid());
    }

    #[test]
    fn upgrade_does_not_launder_an_altered_envelope() {
        // Contents edited under a recorded hash that no longer covers them: migration must leave
        // the row broken rather than derive a fresh hash from unverified contents.
        let mut baseline = capture_runtime_scenario_baseline(
            "release-1",
            &document(),
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenarios("Welcome"),
        );
        legacy_form(&mut baseline);
        baseline.scenarios = scenarios("Altered");
        assert!(!baseline.has_legacy_hash());
        assert!(!baseline.upgrade_legacy_hash());
        assert!(!baseline.has_valid_hash());
        assert!(!baseline.is_valid());
    }

    #[test]
    fn invalid_integrity_hash_blocks_release() {
        let document = document();
        let mut baseline = capture_runtime_scenario_baseline(
            "release-1",
            &document,
            &PageSelection::First,
            &RenderPolicy::default(),
            &scenarios("Welcome"),
        );
        baseline.baseline_hash = "tampered".to_string();
        let evaluation = evaluate_runtime_scenario_release(
            &document,
            Some(&baseline),
            RuntimeScenarioReleasePolicy::block_broken(),
        );
        assert!(!evaluation.allowed);
        assert_eq!(
            evaluation.status,
            RuntimeScenarioReleaseStatus::BaselineInvalid
        );
    }

    #[test]
    fn required_baseline_blocks_when_missing() {
        let evaluation = evaluate_runtime_scenario_release(
            &document(),
            None,
            RuntimeScenarioReleasePolicy::block_broken(),
        );
        assert!(!evaluation.allowed);
        assert_eq!(
            evaluation.status,
            RuntimeScenarioReleaseStatus::BaselineMissing
        );
    }
}
