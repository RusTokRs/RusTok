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
