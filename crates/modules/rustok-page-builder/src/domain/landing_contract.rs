use crate::{
    LandingPropertyValidationReport, LandingReadinessPolicy, LandingReadinessReport,
    domain::landing_readiness::{
        evaluate_materialized_landing_readiness, materialize_landing_structural_document,
    },
    evaluate_landing_readiness,
};
use fly::{
    ComponentNode, ComponentObject, FlyError, FlyResult, PageSelection, ProjectDocument,
    RegistrySet, RenderPolicy, render_page,
};
use rustok_page_builder_ports::landing_artifact::{
    ComponentRegistryManifest, FLY_LANDING_SECTION_FIELD, LandingRenderedPage,
    LandingRendererManifest, LandingSectionKind, LandingSectionSnapshot,
    RegistryCompatibilityReport, StaticLandingArtifact, StaticLandingBuildIdentity,
    StaticLandingPage,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LandingSectionIssueKind {
    InvalidMarker,
    WrongRootType,
    MissingRequiredComponent,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LandingSectionIssue {
    pub page_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component_id: Option<String>,
    pub kind: LandingSectionIssueKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_component_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LandingSectionPageManifest {
    pub page_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    #[serde(default)]
    pub sections: Vec<LandingSectionSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LandingSectionValidationReport {
    pub valid: bool,
    #[serde(default)]
    pub pages: Vec<LandingSectionPageManifest>,
    #[serde(default)]
    pub issues: Vec<LandingSectionIssue>,
}

impl LandingSectionValidationReport {
    pub fn for_document(document: &ProjectDocument) -> FlyResult<Self> {
        let mut pages = Vec::with_capacity(document.project().pages.len());
        let mut issues = Vec::new();

        for (page_index, page) in document.project().pages.iter().enumerate() {
            let mut sections = Vec::new();
            if let Some(root) = page.component.as_ref() {
                collect_landing_sections(
                    root,
                    page_index,
                    page.id.as_deref(),
                    &format!("project.pages[{page_index}].component"),
                    &mut sections,
                    &mut issues,
                )?;
            }
            pages.push(LandingSectionPageManifest {
                page_index,
                page_id: page.id.clone(),
                sections,
            });
        }

        Ok(Self {
            valid: issues.is_empty(),
            pages,
            issues,
        })
    }
}

fn collect_landing_sections(
    node: &ComponentNode,
    page_index: usize,
    page_id: Option<&str>,
    path: &str,
    sections: &mut Vec<LandingSectionSnapshot>,
    issues: &mut Vec<LandingSectionIssue>,
) -> FlyResult<()> {
    let Some(component) = node.as_object() else {
        return Ok(());
    };

    if let Some(marker) = component.extensions.get(FLY_LANDING_SECTION_FIELD) {
        validate_landing_section(
            component, marker, page_index, page_id, path, sections, issues,
        )?;
    }

    for (index, child) in component.children().iter().enumerate() {
        collect_landing_sections(
            child,
            page_index,
            page_id,
            &format!("{path}.components[{index}]"),
            sections,
            issues,
        )?;
    }
    Ok(())
}

fn validate_landing_section(
    component: &ComponentObject,
    marker: &Value,
    page_index: usize,
    page_id: Option<&str>,
    path: &str,
    sections: &mut Vec<LandingSectionSnapshot>,
    issues: &mut Vec<LandingSectionIssue>,
) -> FlyResult<()> {
    let component_id = component.id.clone();
    let Some(marker) = marker.as_str() else {
        issues.push(LandingSectionIssue {
            page_index,
            page_id: page_id.map(ToString::to_string),
            path: path.to_string(),
            component_id,
            kind: LandingSectionIssueKind::InvalidMarker,
            marker: Some(marker.to_string()),
            required_component_type: None,
        });
        return Ok(());
    };
    let Some(kind) = LandingSectionKind::from_marker(marker) else {
        issues.push(LandingSectionIssue {
            page_index,
            page_id: page_id.map(ToString::to_string),
            path: path.to_string(),
            component_id,
            kind: LandingSectionIssueKind::InvalidMarker,
            marker: Some(marker.to_string()),
            required_component_type: None,
        });
        return Ok(());
    };

    if component.component_type() != "section" {
        issues.push(LandingSectionIssue {
            page_index,
            page_id: page_id.map(ToString::to_string),
            path: path.to_string(),
            component_id: component.id.clone(),
            kind: LandingSectionIssueKind::WrongRootType,
            marker: Some(kind.as_str().to_string()),
            required_component_type: Some("section".to_string()),
        });
    }

    let mut component_types = BTreeMap::<String, usize>::new();
    collect_component_type_counts(component, &mut component_types);
    for required in kind.required_component_types() {
        if component_types.get(*required).copied().unwrap_or_default() == 0 {
            issues.push(LandingSectionIssue {
                page_index,
                page_id: page_id.map(ToString::to_string),
                path: path.to_string(),
                component_id: component.id.clone(),
                kind: LandingSectionIssueKind::MissingRequiredComponent,
                marker: Some(kind.as_str().to_string()),
                required_component_type: Some((*required).to_string()),
            });
        }
    }

    sections.push(LandingSectionSnapshot::from_component(
        path, kind, component,
    )?);
    Ok(())
}

fn collect_component_type_counts(
    component: &ComponentObject,
    counts: &mut BTreeMap<String, usize>,
) {
    *counts
        .entry(component.component_type().to_string())
        .or_default() += 1;
    for child in component.children() {
        if let Some(child) = child.as_object() {
            collect_component_type_counts(child, counts);
        }
    }
}

/// Framework-neutral rendering boundary for static landing output.
///
/// Fly ships the canonical HTML renderer. Leptos and Dioxus adapters can implement this trait
/// without changing the document model, readiness checks or artifact persistence contract.
pub trait LandingRenderer: Send + Sync {
    fn manifest(&self) -> LandingRendererManifest;

    fn render_page(
        &self,
        document: &ProjectDocument,
        page_index: usize,
        policy: &RenderPolicy,
    ) -> FlyResult<LandingRenderedPage>;
}

pub const FLY_HTML_RENDERER_ID: &str = "fly_html";

#[derive(Debug, Clone, Copy, Default)]
pub struct FlyHtmlLandingRenderer;

impl LandingRenderer for FlyHtmlLandingRenderer {
    fn manifest(&self) -> LandingRendererManifest {
        LandingRendererManifest::new(FLY_HTML_RENDERER_ID, env!("CARGO_PKG_VERSION"))
    }

    fn render_page(
        &self,
        document: &ProjectDocument,
        page_index: usize,
        policy: &RenderPolicy,
    ) -> FlyResult<LandingRenderedPage> {
        let rendered = render_page(document, &PageSelection::Index(page_index), policy)?;
        let document_html = rendered.document_html();
        Ok(LandingRenderedPage {
            page_index,
            page_id: rendered.page_id,
            slug: rendered.metadata.slug,
            head: rendered.head,
            document_html,
            body_html: rendered.html,
            css: rendered.css,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StaticLandingBuildResult {
    pub ready: bool,
    pub readiness: LandingReadinessReport,
    pub registry_compatibility: RegistryCompatibilityReport,
    pub landing_sections: LandingSectionValidationReport,
    pub landing_properties: LandingPropertyValidationReport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<StaticLandingArtifact>,
}

pub fn build_static_landing_artifact(
    document: &ProjectDocument,
    registries: &RegistrySet,
    readiness_policy: LandingReadinessPolicy,
    render_policy: &RenderPolicy,
) -> FlyResult<StaticLandingBuildResult> {
    build_static_landing_artifact_with_renderer(
        document,
        registries,
        readiness_policy,
        render_policy,
        &FlyHtmlLandingRenderer,
    )
}

pub fn build_static_landing_artifact_with_renderer<R>(
    document: &ProjectDocument,
    registries: &RegistrySet,
    readiness_policy: LandingReadinessPolicy,
    render_policy: &RenderPolicy,
    renderer: &R,
) -> FlyResult<StaticLandingBuildResult>
where
    R: LandingRenderer + ?Sized,
{
    build_static_landing_artifact_impl(
        document,
        registries,
        readiness_policy,
        render_policy,
        renderer,
        false,
    )
}

pub(crate) fn build_materialized_static_landing_artifact_with_renderer<R>(
    document: &ProjectDocument,
    registries: &RegistrySet,
    readiness_policy: LandingReadinessPolicy,
    render_policy: &RenderPolicy,
    renderer: &R,
) -> FlyResult<StaticLandingBuildResult>
where
    R: LandingRenderer + ?Sized,
{
    build_static_landing_artifact_impl(
        document,
        registries,
        readiness_policy,
        render_policy,
        renderer,
        true,
    )
}

fn build_static_landing_artifact_impl<R>(
    document: &ProjectDocument,
    registries: &RegistrySet,
    readiness_policy: LandingReadinessPolicy,
    render_policy: &RenderPolicy,
    renderer: &R,
    already_materialized: bool,
) -> FlyResult<StaticLandingBuildResult>
where
    R: LandingRenderer + ?Sized,
{
    let registry = ComponentRegistryManifest::for_document(document, registries);
    let registry_compatibility = registry.compatibility_with(registries);
    let landing_sections = LandingSectionValidationReport::for_document(document)?;
    let landing_properties = LandingPropertyValidationReport::for_document(document);
    let readiness = if already_materialized {
        evaluate_materialized_landing_readiness(document, readiness_policy)
    } else {
        evaluate_landing_readiness(document, readiness_policy)
    };
    let ready = readiness.ready
        && registry_compatibility.compatible
        && landing_sections.valid
        && landing_properties.valid;
    if !ready {
        return Ok(StaticLandingBuildResult {
            ready,
            readiness,
            registry_compatibility,
            landing_sections,
            landing_properties,
            artifact: None,
        });
    }

    let identity = StaticLandingBuildIdentity::capture(
        document,
        renderer.manifest(),
        &registry,
        render_policy,
    )?;

    let render_document = if already_materialized {
        std::borrow::Cow::Borrowed(document)
    } else {
        let mut structural_issues = Vec::new();
        std::borrow::Cow::Owned(materialize_landing_structural_document(
            document,
            &mut structural_issues,
        ))
    };
    let mut pages = Vec::with_capacity(render_document.project().pages.len());
    for (page_index, _) in render_document.project().pages.iter().enumerate() {
        let rendered = renderer.render_page(&render_document, page_index, render_policy)?;
        if rendered.page_index != page_index {
            return Err(FlyError::Encode(format!(
                "landing renderer returned page index {} for requested page {page_index}",
                rendered.page_index
            )));
        }
        if rendered.document_html.trim().is_empty() || rendered.body_html.trim().is_empty() {
            return Err(FlyError::Encode(format!(
                "landing renderer returned empty output for page {page_index}"
            )));
        }
        pages.push(StaticLandingPage::from_rendered(
            rendered,
            landing_sections.pages[page_index].sections.clone(),
        ));
    }

    let artifact = StaticLandingArtifact::from_pages(identity, registry, pages)?;

    Ok(StaticLandingBuildResult {
        ready,
        readiness,
        registry_compatibility,
        landing_sections,
        landing_properties,
        artifact: Some(artifact),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly::GrapesJsCodec;
    use serde_json::json;

    fn ready_project() -> ProjectDocument {
        GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "flyPageMeta": {
                    "title": "Home",
                    "description": "A stable landing page",
                    "slug": "home"
                },
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "hero-title",
                        "type": "heading",
                        "tagName": "h1",
                        "content": "Stable landing"
                    }]
                }
            }]
        }))
        .expect("ready project")
    }

    fn project_with_section(section: Value) -> ProjectDocument {
        GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "flyPageMeta": {
                    "title": "Home",
                    "description": "A stable landing page",
                    "slug": "home"
                },
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [section]
                }
            }]
        }))
        .expect("landing project")
    }

    fn builtin_section(kind: LandingSectionKind) -> Value {
        let registries = RegistrySet::with_builtins();
        let block = registries
            .blocks
            .get(kind.block_id())
            .expect("built-in landing block");
        let mut value = serde_json::to_value(&block.component).expect("component JSON");
        value
            .as_object_mut()
            .expect("landing root object")
            .insert("id".to_string(), Value::String(kind.as_str().to_string()));
        value
    }

    #[test]
    fn registry_manifest_contains_only_used_components_in_stable_order() {
        let manifest = ComponentRegistryManifest::for_document(
            &ready_project(),
            &RegistrySet::with_builtins(),
        );
        assert_eq!(
            manifest
                .components
                .iter()
                .map(|component| component.component_type.as_str())
                .collect::<Vec<_>>(),
            vec!["heading", "wrapper"]
        );
        assert!(
            manifest
                .components
                .iter()
                .all(|component| component.provider.is_some())
        );
    }

    #[test]
    fn static_artifact_is_deterministic_and_contains_complete_html() {
        let project = ready_project();
        let registries = RegistrySet::with_builtins();
        let first = build_static_landing_artifact(
            &project,
            &registries,
            LandingReadinessPolicy::default(),
            &RenderPolicy::default(),
        )
        .expect("first build");
        let second = build_static_landing_artifact(
            &project,
            &registries,
            LandingReadinessPolicy::default(),
            &RenderPolicy::default(),
        )
        .expect("second build");
        assert!(first.ready);
        assert!(first.landing_sections.valid);
        let first = first.artifact.expect("artifact");
        let second = second.artifact.expect("artifact");
        assert_eq!(first.artifact_hash, second.artifact_hash);
        assert_eq!(first.artifact_hash.len(), 64);
        assert_eq!(first.identity.source_hash.len(), 64);
        assert_eq!(first.identity.build_hash.len(), 64);
        assert_eq!(first.pages[0].content_hash, second.pages[0].content_hash);
        assert!(first.pages[0].landing_sections.is_empty());
        assert!(first.pages[0].document_html.starts_with("<!doctype html>"));
        assert!(first.pages[0].document_html.contains("<title>Home</title>"));
        assert!(first.pages[0].body_html.contains("Stable landing"));
        first.verify_integrity().expect("valid artifact");
    }

    #[test]
    fn static_artifact_keeps_sections_on_their_own_pages() {
        let project = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "flyPageMeta": { "title": "Home", "description": "Home page", "slug": "home" },
                "component": {
                    "id": "home-root", "type": "wrapper",
                    "components": [{ "id": "home-title", "type": "heading", "tagName": "h1", "content": "Home" }]
                }
            }, {
                "id": "about",
                "flyPageMeta": { "title": "About", "description": "About page", "slug": "about" },
                "component": {
                    "id": "about-root", "type": "wrapper",
                    "components": [builtin_section(LandingSectionKind::Hero)]
                }
            }]
        }))
        .expect("project");
        let result = build_static_landing_artifact(
            &project,
            &RegistrySet::with_builtins(),
            LandingReadinessPolicy::default(),
            &RenderPolicy::default(),
        )
        .expect("build");
        assert!(result.ready, "{:?}", result.readiness.issues);
        let artifact = result.artifact.expect("artifact");
        assert_eq!(artifact.pages.len(), 2);
        for (index, page) in artifact.pages.iter().enumerate() {
            assert_eq!(page.page_index, index);
            assert_eq!(
                page.landing_sections,
                result.landing_sections.pages[index].sections
            );
        }
        assert_eq!(artifact.pages[0].page_id.as_deref(), Some("home"));
        assert!(artifact.pages[0].landing_sections.is_empty());
        assert_eq!(artifact.pages[1].page_id.as_deref(), Some("about"));
        assert_eq!(artifact.pages[1].landing_sections.len(), 1);
        assert_eq!(
            artifact.pages[1].landing_sections[0].kind,
            LandingSectionKind::Hero
        );
        artifact.verify_integrity().expect("valid artifact");
    }

    #[derive(Debug, Clone, Copy)]
    struct ReleasedRenderer {
        release: &'static str,
    }

    impl LandingRenderer for ReleasedRenderer {
        fn manifest(&self) -> LandingRendererManifest {
            LandingRendererManifest::new("test_html", self.release)
        }

        fn render_page(
            &self,
            document: &ProjectDocument,
            page_index: usize,
            policy: &RenderPolicy,
        ) -> FlyResult<LandingRenderedPage> {
            FlyHtmlLandingRenderer.render_page(document, page_index, policy)
        }
    }

    #[test]
    fn renderer_release_is_part_of_build_identity() {
        let project = ready_project();
        let registries = RegistrySet::with_builtins();
        let first = build_static_landing_artifact_with_renderer(
            &project,
            &registries,
            LandingReadinessPolicy::default(),
            &RenderPolicy::default(),
            &ReleasedRenderer { release: "1" },
        )
        .expect("first renderer build")
        .artifact
        .expect("first artifact");
        let second = build_static_landing_artifact_with_renderer(
            &project,
            &registries,
            LandingReadinessPolicy::default(),
            &RenderPolicy::default(),
            &ReleasedRenderer { release: "2" },
        )
        .expect("second renderer build")
        .artifact
        .expect("second artifact");

        assert_eq!(first.identity.source_hash, second.identity.source_hash);
        assert_ne!(first.identity.build_hash, second.identity.build_hash);
        assert_ne!(first.artifact_hash, second.artifact_hash);
    }

    #[test]
    fn static_artifact_renders_structural_runtime_materialization() {
        let project = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "flyPageMeta": {
                    "title": "Home",
                    "description": "A stable landing page",
                    "slug": "home"
                },
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "tagName": "main",
                    "components": [{
                        "id": "hero-title",
                        "type": "heading",
                        "tagName": "h1",
                        "content": "Stable landing"
                    }, {
                        "id": "about-action",
                        "type": "button",
                        "content": "About",
                        "flyAction": { "kind": "navigate_page", "page_id": "about" }
                    }]
                }
            }, {
                "id": "about",
                "flyPageMeta": {
                    "title": "About",
                    "description": "About page",
                    "slug": "about"
                },
                "component": {
                    "id": "about-root",
                    "type": "wrapper",
                    "tagName": "main",
                    "components": [{
                        "id": "about-title",
                        "type": "heading",
                        "tagName": "h1",
                        "content": "About"
                    }]
                }
            }]
        }))
        .expect("project");
        let artifact = build_static_landing_artifact(
            &project,
            &RegistrySet::with_builtins(),
            LandingReadinessPolicy::default(),
            &RenderPolicy::default(),
        )
        .expect("build")
        .artifact
        .expect("artifact");
        assert!(artifact.pages[0].body_html.contains("href=\"/about\""));
        assert!(
            artifact.pages[0]
                .body_html
                .contains("data-fly-action-kind=\"navigate_page\"")
        );
    }

    #[test]
    fn artifact_integrity_detects_document_tampering() {
        let project = ready_project();
        let mut artifact = build_static_landing_artifact(
            &project,
            &RegistrySet::with_builtins(),
            LandingReadinessPolicy::default(),
            &RenderPolicy::default(),
        )
        .expect("build")
        .artifact
        .expect("artifact");
        artifact.pages[0]
            .document_html
            .push_str("<!-- tampered -->");
        assert!(artifact.verify_integrity().is_err());
    }

    #[test]
    fn typed_landing_section_is_validated_and_snapshotted() {
        let project = project_with_section(builtin_section(LandingSectionKind::Hero));
        let result = build_static_landing_artifact(
            &project,
            &RegistrySet::with_builtins(),
            LandingReadinessPolicy::default(),
            &RenderPolicy::default(),
        )
        .expect("landing build");
        assert!(result.ready);
        assert!(result.landing_sections.valid);
        assert!(result.landing_sections.issues.is_empty());
        let artifact = result.artifact.expect("artifact");
        assert_eq!(artifact.pages[0].landing_sections.len(), 1);
        assert_eq!(
            artifact.pages[0].landing_sections[0].kind,
            LandingSectionKind::Hero
        );
        assert!(
            !artifact.pages[0].landing_sections[0]
                .content_hash
                .is_empty()
        );
    }

    #[test]
    fn malformed_typed_section_blocks_static_artifact() {
        let project = project_with_section(json!({
            "id": "broken-hero",
            "type": "section",
            "flyLandingSection": "hero",
            "components": [{ "type": "text", "content": "Only copy" }]
        }));
        let result = build_static_landing_artifact(
            &project,
            &RegistrySet::with_builtins(),
            LandingReadinessPolicy::default(),
            &RenderPolicy::default(),
        )
        .expect("landing build");
        assert!(!result.ready);
        assert!(!result.landing_sections.valid);
        assert!(result.artifact.is_none());
        assert!(result.landing_sections.issues.iter().any(|issue| {
            issue.kind == LandingSectionIssueKind::MissingRequiredComponent
                && issue.required_component_type.as_deref() == Some("heading")
        }));
        assert!(result.landing_sections.issues.iter().any(|issue| {
            issue.kind == LandingSectionIssueKind::MissingRequiredComponent
                && issue.required_component_type.as_deref() == Some("button")
        }));
    }

    #[test]
    fn unknown_section_marker_is_rejected() {
        let project = project_with_section(json!({
            "id": "unknown-section",
            "type": "section",
            "flyLandingSection": "unknown",
            "components": []
        }));
        let report = LandingSectionValidationReport::for_document(&project).expect("report");
        assert!(!report.valid);
        assert_eq!(report.issues.len(), 1);
        assert_eq!(
            report.issues[0].kind,
            LandingSectionIssueKind::InvalidMarker
        );
    }

    #[test]
    fn faq_and_pricing_sections_are_recognized_and_validated() {
        let project = project_with_section(json!({
            "id": "faq-sec",
            "type": "section",
            "flyLandingSection": "faq",
            "components": [
                { "type": "heading", "content": "FAQ" },
                { "type": "accordion" }
            ]
        }));
        let report = LandingSectionValidationReport::for_document(&project).expect("report");
        assert!(report.valid);
        assert_eq!(report.pages[0].sections.len(), 1);
        assert_eq!(report.pages[0].sections[0].kind, LandingSectionKind::Faq);

        let pricing_project = project_with_section(json!({
            "id": "pricing-sec",
            "type": "section",
            "flyLandingSection": "pricing",
            "components": [
                { "type": "heading", "content": "Pricing" },
                { "type": "pricing_table" }
            ]
        }));
        let report =
            LandingSectionValidationReport::for_document(&pricing_project).expect("report");
        assert!(report.valid);
        assert_eq!(report.pages[0].sections.len(), 1);
        assert_eq!(
            report.pages[0].sections[0].kind,
            LandingSectionKind::Pricing
        );
    }

    #[test]
    fn newsletter_and_lead_capture_sections_are_recognized_and_validated() {
        let newsletter_project = project_with_section(json!({
            "id": "newsletter-sec",
            "type": "section",
            "flyLandingSection": "newsletter",
            "components": [
                { "type": "heading", "content": "Newsletter" },
                { "type": "text", "content": "Subscribe" },
                {
                    "type": "form",
                    "components": [
                        { "type": "input" },
                        { "type": "submit" }
                    ]
                }
            ]
        }));
        let report =
            LandingSectionValidationReport::for_document(&newsletter_project).expect("report");
        assert!(report.valid);
        assert_eq!(report.pages[0].sections.len(), 1);
        assert_eq!(
            report.pages[0].sections[0].kind,
            LandingSectionKind::Newsletter
        );

        let lead_capture_project = project_with_section(json!({
            "id": "lead-capture-sec",
            "type": "section",
            "flyLandingSection": "lead_capture",
            "components": [
                { "type": "heading", "content": "Request Demo" },
                { "type": "text", "content": "Tell us about your team" },
                {
                    "type": "form",
                    "components": [
                        { "type": "input" },
                        { "type": "submit" }
                    ]
                }
            ]
        }));
        let report =
            LandingSectionValidationReport::for_document(&lead_capture_project).expect("report");
        assert!(report.valid);
        assert_eq!(report.pages[0].sections.len(), 1);
        assert_eq!(
            report.pages[0].sections[0].kind,
            LandingSectionKind::LeadCapture
        );
    }
}
