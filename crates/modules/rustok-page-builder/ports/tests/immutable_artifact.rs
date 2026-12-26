use fly::{GrapesJsCodec, PageSelection, ProjectHash, RegistrySet, RenderPolicy};
use rustok_page_builder_ports::{
    dto::PageBuilderPreviewRuntime,
    landing_artifact::{
        ComponentRegistryManifest, LandingRenderedPage, LandingRendererManifest, PageHead,
        StaticLandingArtifact, StaticLandingBuildIdentity, StaticLandingPage,
    },
    materialization::PageBuilderMaterializedStaticLandingArtifact,
    scenario::{
        RuntimeScenarioRenderCase, RuntimeScenarioRenderMatrix, RuntimeScenarioRenderSnapshot,
    },
};
use serde_json::json;
use sha2::{Digest, Sha256};

fn fixture() -> PageBuilderMaterializedStaticLandingArtifact {
    let document = GrapesJsCodec::decode_value(json!({"pages":[]})).expect("portable source");
    let registry =
        ComponentRegistryManifest::for_document(&document, &RegistrySet::with_builtins());
    let policy = RenderPolicy::default();
    let identity = StaticLandingBuildIdentity::capture(
        &document,
        LandingRendererManifest::new("fixture", "1"),
        &registry,
        &policy,
    )
    .expect("build identity");
    let html = "<!doctype html><html><body><p>Stored</p></body></html>".to_string();
    let fingerprint = ProjectHash::from_bytes(html.as_bytes()).hex();
    let page = StaticLandingPage::from_rendered(
        LandingRenderedPage {
            page_index: 0,
            page_id: Some("home".into()),
            slug: Some("home".into()),
            head: PageHead::default(),
            document_html: html,
            body_html: "<p>Stored</p>".into(),
            css: String::new(),
        },
        vec![],
    );
    let artifact =
        StaticLandingArtifact::from_pages(identity, registry, vec![page]).expect("artifact");
    let case: RuntimeScenarioRenderCase = serde_json::from_value(json!({
        "scenario_id":"review", "scenario_label":"Review", "rendered":true,
        "page_id":"home", "html_hash":"html", "css_hash":"css", "document_hash":fingerprint,
        "diagnostics":[], "defaults_applied":0, "computed_applied":0, "computed_fallbacks":0,
        "unresolved_computed":0, "context_type_mismatches":0, "applied_bindings":0,
        "fallback_bindings":0, "unresolved_bindings":0, "evaluated_conditions":0,
        "hidden_components":0, "repeated_nodes":0, "error":null
    }))
    .expect("captured case");
    let snapshot = RuntimeScenarioRenderSnapshot::from_matrix(
        PageSelection::Index(0),
        policy,
        RuntimeScenarioRenderMatrix {
            cases: vec![case],
            rendered_count: 1,
            unique_html_outputs: 1,
            ..RuntimeScenarioRenderMatrix::default()
        },
    );
    PageBuilderMaterializedStaticLandingArtifact::from_capture(
        PageBuilderPreviewRuntime::new(json!({}), Some("review".into())),
        vec![snapshot],
        artifact,
    )
    .expect("materialized evidence")
}

fn sha(value: &impl serde::Serialize) -> String {
    Sha256::digest(serde_json::to_vec(value).expect("canonical wire"))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn independent_reader_verifies_the_exact_existing_wire_digest_without_native_renderer() {
    let materialized = fixture();
    let artifact = &materialized.artifact;
    let id = &materialized.identity;
    // Independent reproduction of the pre-migration hash tuples pins the retained wire format.
    assert_eq!(
        artifact.identity.build_hash,
        sha(&(
            &artifact.identity.source_hash,
            &artifact.identity.renderer,
            &artifact.identity.registry_hash,
            &artifact.identity.render_policy_hash,
        ))
    );
    assert_eq!(
        artifact.artifact_hash,
        sha(&(&artifact.identity, &artifact.registry, &artifact.pages))
    );
    assert_eq!(
        id.runtime_snapshot_hash,
        sha(&materialized.runtime_snapshots)
    );
    assert_eq!(
        id.materialization_hash,
        sha(&(
            &id.format,
            &id.runtime_context_hash,
            &id.runtime_scenario_id,
            &id.runtime_snapshot_hash,
            &id.static_build_hash,
            &id.static_artifact_hash,
        ))
    );
    let wire = serde_json::to_vec(&materialized).expect("serialize retained envelope");
    let decoded: PageBuilderMaterializedStaticLandingArtifact =
        serde_json::from_slice(&wire).expect("deserialize retained envelope");
    assert_eq!(decoded, materialized);
    assert!(decoded.verify_integrity().is_ok());
}

#[test]
fn stored_envelope_rejects_changed_payload_and_substituted_proof() {
    let good = fixture();
    let mut bad = good.clone();
    bad.artifact.pages[0].document_html.push('!');
    assert!(bad.verify_integrity().is_err());
    let mut bad = good.clone();
    bad.identity.runtime_context_hash = "a".repeat(64);
    assert!(bad.verify_integrity().is_err());
    let mut bad = good.clone();
    bad.runtime_snapshots.clear();
    assert!(bad.verify_integrity().is_err());
    let mut bad = good.clone();
    bad.runtime_snapshots[0].cases[0].page_id = Some("another-page".into());
    // Recompute the outer hashes: the structural match is independently enforced.
    bad.identity.runtime_snapshot_hash = sha(&bad.runtime_snapshots);
    let id = &mut bad.identity;
    id.materialization_hash = sha(&(
        &id.format,
        &id.runtime_context_hash,
        &id.runtime_scenario_id,
        &id.runtime_snapshot_hash,
        &id.static_build_hash,
        &id.static_artifact_hash,
    ));
    assert!(bad.verify_integrity().is_err());
    let mut bad = good;
    bad.artifact.pages[0].body_html.push('!');
    assert!(bad.verify_integrity().is_err());
}
