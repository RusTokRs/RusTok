use async_trait::async_trait;
use rustok_api::{PortActor, PortContext};
use rustok_page_builder_ports::{
    PageBuilderReviewedPublishRuntime,
    dto::{PageBuilderCapabilityRequest, PageBuilderPreviewRuntime, PreviewPageBuilderInput},
    preview_port::PageBuilderPreviewRenderingPort,
    service::{PageBuilderServiceError, PageBuilderServiceResult},
};
use serde_json::json;

struct ContextCheckingRenderer;

#[async_trait]
impl PageBuilderPreviewRenderingPort for ContextCheckingRenderer {
    async fn render_preview(
        &self,
        context: &PortContext,
        input: &PreviewPageBuilderInput,
    ) -> PageBuilderServiceResult<String> {
        input
            .runtime
            .validate()
            .map_err(|error| PageBuilderServiceError::Validation(error.to_string()))?;
        if context.tenant_id != "tenant-1" || input.page_id != "home" {
            return Err(PageBuilderServiceError::Forbidden(
                "unexpected fixture scope".into(),
            ));
        }
        Ok(input.runtime.scenario_id.clone().unwrap_or_default())
    }
}

#[tokio::test]
async fn external_consumer_uses_the_same_context_and_wire_envelope_without_owner_runtime() {
    let context = PortContext::new("tenant-1", PortActor::user("actor-1"), "en", "trace-1");
    let input = PreviewPageBuilderInput::new("home", json!({"pages": []})).with_runtime(
        PageBuilderPreviewRuntime::new(
            json!({"page": {"title": "Welcome"}}),
            Some("desktop".into()),
        ),
    );
    let envelope = PageBuilderCapabilityRequest::Preview(input.clone());
    let wire = serde_json::to_vec(&envelope).expect("serialize request");
    assert_eq!(
        serde_json::from_slice::<PageBuilderCapabilityRequest>(&wire).expect("deserialize request"),
        envelope
    );
    let renderer: &dyn PageBuilderPreviewRenderingPort = &ContextCheckingRenderer;
    assert_eq!(
        renderer
            .render_preview(&context, &input)
            .await
            .expect("admitted fixture"),
        "desktop"
    );
    let other = PortContext::new("other", PortActor::user("actor-1"), "en", "trace-2");
    assert!(matches!(
        renderer.render_preview(&other, &input).await,
        Err(PageBuilderServiceError::Forbidden(_))
    ));
}

#[test]
fn reviewed_runtime_roundtrip_protects_exact_scenario_and_context_identity() {
    let runtime =
        PageBuilderReviewedPublishRuntime::new("desktop", json!({"page": {"title": "Welcome"}}))
            .expect("review");
    let wire = serde_json::to_value(&runtime).expect("serialize review");
    let mut decoded: PageBuilderReviewedPublishRuntime =
        serde_json::from_value(wire).expect("decode review");
    assert_eq!(
        decoded
            .preview_runtime()
            .expect("validated review")
            .scenario_id
            .as_deref(),
        Some("desktop")
    );
    decoded.context["page"]["title"] = json!("Changed");
    assert!(decoded.validate().is_err());
}

#[test]
fn portable_health_policy_only_narrows_the_configured_rollout() {
    use rustok_page_builder_ports::{
        health::{ProviderHealthSnapshot, ProviderHealthState, ProviderSloObservations},
        rollout::{BuilderCapabilityFlags, BuilderToggleProfile, effective_provider_runtime_flags},
    };
    let observed = ProviderHealthSnapshot::evaluate(ProviderSloObservations {
        preview_p95_ms: 1_501,
        publish_p95_ms: 3_000,
        sanitize_failure_rate: 0.01,
        runtime_error_rate: 0.01,
    });
    let wire = serde_json::to_vec(&observed).expect("health projection");
    let snapshot: ProviderHealthSnapshot =
        serde_json::from_slice(&wire).expect("health projection");
    assert_eq!(snapshot.state, ProviderHealthState::Degraded);
    assert_eq!(
        effective_provider_runtime_flags(&BuilderCapabilityFlags::default(), Some(&snapshot)),
        BuilderToggleProfile::PublishOff.flags(),
    );
    assert_eq!(
        effective_provider_runtime_flags(
            &BuilderToggleProfile::BuilderOff.flags(),
            Some(&snapshot)
        ),
        BuilderToggleProfile::BuilderOff.flags(),
    );
}

#[test]
fn retained_baseline_is_verified_without_a_renderer_and_invalid_input_never_captures() {
    use fly::{PageSelection, RenderPolicy};
    use rustok_page_builder_ports::scenario::{
        RuntimeContextScenario, RuntimeScenarioReleaseBaseline, RuntimeScenarioReleasePolicy,
        RuntimeScenarioReleaseStatus, RuntimeScenarioRenderCase, RuntimeScenarioRenderMatrix,
        RuntimeScenarioRenderSnapshot, evaluate_runtime_scenario_release_with,
    };
    // An independently supplied already-rendered projection; it establishes no publish authority.
    let case: RuntimeScenarioRenderCase = serde_json::from_value(json!({
        "scenario_id": "desktop", "scenario_label": "Desktop", "rendered": true,
        "page_id": "home", "html_hash": "html", "css_hash": "css", "document_hash": "document",
        "diagnostics": [], "defaults_applied": 0, "computed_applied": 0,
        "computed_fallbacks": 0, "unresolved_computed": 0, "context_type_mismatches": 0,
        "applied_bindings": 0, "fallback_bindings": 0, "unresolved_bindings": 0,
        "evaluated_conditions": 0, "hidden_components": 0, "repeated_nodes": 0, "error": null
    }))
    .expect("render case");
    let snapshot = RuntimeScenarioRenderSnapshot::from_matrix(
        PageSelection::First,
        RenderPolicy::default(),
        RuntimeScenarioRenderMatrix {
            cases: vec![case],
            rendered_count: 1,
            unique_html_outputs: 1,
            ..RuntimeScenarioRenderMatrix::default()
        },
    );
    let baseline = RuntimeScenarioReleaseBaseline::from_snapshot(
        "review",
        "source".into(),
        vec![RuntimeContextScenario::new("desktop", "Desktop", json!({}))],
        snapshot.clone(),
    );
    assert!(baseline.is_valid());
    let wire = serde_json::to_vec(&baseline).expect("baseline");
    let mut received: RuntimeScenarioReleaseBaseline =
        serde_json::from_slice(&wire).expect("baseline");
    assert_eq!(received, baseline);
    let evaluation = evaluate_runtime_scenario_release_with(
        Some(&received),
        RuntimeScenarioReleasePolicy::require_stable(),
        |_| snapshot,
    );
    assert!(evaluation.allowed);
    assert_eq!(evaluation.status, RuntimeScenarioReleaseStatus::Stable);
    received.snapshot.cases[0].scenario_label = "tampered".into();
    assert!(!received.is_valid());
    for (baseline, policy, expected) in [
        (
            Some(&received),
            RuntimeScenarioReleasePolicy::require_stable(),
            RuntimeScenarioReleaseStatus::BaselineInvalid,
        ),
        (
            None,
            RuntimeScenarioReleasePolicy::require_stable(),
            RuntimeScenarioReleaseStatus::BaselineMissing,
        ),
        (
            Some(&received),
            RuntimeScenarioReleasePolicy::disabled(),
            RuntimeScenarioReleaseStatus::Disabled,
        ),
    ] {
        let result = evaluate_runtime_scenario_release_with(baseline, policy, |_| {
            panic!("must not capture")
        });
        assert_eq!(result.status, expected);
        assert!(result.candidate_snapshot.is_none());
        assert_eq!(
            result.allowed,
            expected == RuntimeScenarioReleaseStatus::Disabled
        );
    }
}
