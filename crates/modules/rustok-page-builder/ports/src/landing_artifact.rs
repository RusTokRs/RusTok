//! Portable immutable landing envelope, registry/section projection and digest contract.
//! Native validation/rendering and Pages storage, publication admission and binding remain separate.
pub use fly::PageHead;
use fly::{
    ComponentObject, FlyError, FlyResult, ProjectDocument, RegistrySet, RenderPolicy,
    ValidationDiagnostic,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Render policy of a public static landing artifact.
///
/// Single source for the publish compiler and for every preview that claims to show what
/// will be published: a preview rendered with a looser policy shows resources the publish
/// step then rejects, turning an authoring mistake into a late, confusing publish failure.
///
/// Public artifacts are served with an HTTPS-only resource CSP, so `http://` subresources
/// are not rendered; everything else follows the Fly default.
pub fn static_publish_render_policy() -> RenderPolicy {
    RenderPolicy {
        allow_http: false,
        ..RenderPolicy::default()
    }
}

pub const FLY_LANDING_SECTION_FIELD: &str = "flyLandingSection";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum LandingSectionKind {
    Hero,
    TwoColumns,
    FeatureGrid,
    CallToAction,
    ContactForm,
    Faq,
    Pricing,
    Newsletter,
    LeadCapture,
}

impl LandingSectionKind {
    pub const ALL: [Self; 9] = [
        Self::Hero,
        Self::TwoColumns,
        Self::FeatureGrid,
        Self::CallToAction,
        Self::ContactForm,
        Self::Faq,
        Self::Pricing,
        Self::Newsletter,
        Self::LeadCapture,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hero => "hero",
            Self::TwoColumns => "two_columns",
            Self::FeatureGrid => "feature_grid",
            Self::CallToAction => "call_to_action",
            Self::ContactForm => "contact_form",
            Self::Faq => "faq",
            Self::Pricing => "pricing",
            Self::Newsletter => "newsletter",
            Self::LeadCapture => "lead_capture",
        }
    }

    pub const fn block_id(self) -> &'static str {
        match self {
            Self::Hero => "fly.hero",
            Self::TwoColumns => "fly.two_columns",
            Self::FeatureGrid => "fly.feature_grid",
            Self::CallToAction => "fly.cta",
            Self::ContactForm => "fly.contact_form",
            Self::Faq => "fly.faq_accordion",
            Self::Pricing => "fly.pricing_section",
            Self::Newsletter => "fly.newsletter_form",
            Self::LeadCapture => "fly.lead_capture_form",
        }
    }

    pub const fn required_component_types(self) -> &'static [&'static str] {
        match self {
            Self::Hero => &["heading", "text", "button"],
            Self::TwoColumns => &["row", "column", "heading", "text", "button", "image"],
            Self::FeatureGrid => &["heading", "grid", "column", "text"],
            Self::CallToAction => &["heading", "text", "button"],
            Self::ContactForm => &["heading", "text", "form", "input", "textarea", "submit"],
            Self::Faq => &["heading", "accordion"],
            Self::Pricing => &["heading", "pricing_table"],
            Self::Newsletter => &["heading", "text", "form", "input", "submit"],
            Self::LeadCapture => &["heading", "text", "form", "input", "submit"],
        }
    }

    pub fn from_marker(marker: &str) -> Option<Self> {
        match marker.trim() {
            "hero" => Some(Self::Hero),
            "two_columns" => Some(Self::TwoColumns),
            "feature_grid" => Some(Self::FeatureGrid),
            "call_to_action" => Some(Self::CallToAction),
            "contact_form" => Some(Self::ContactForm),
            "faq" => Some(Self::Faq),
            "pricing" => Some(Self::Pricing),
            "newsletter" => Some(Self::Newsletter),
            "lead_capture" => Some(Self::LeadCapture),
            _ => None,
        }
    }
}

impl std::fmt::Display for LandingSectionKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LandingSectionSnapshot {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component_id: Option<String>,
    pub kind: LandingSectionKind,
    pub content_hash: String,
}

impl LandingSectionSnapshot {
    /// Capture the exact section payload fingerprint without performing section admission.
    pub fn from_component(
        path: &str,
        kind: LandingSectionKind,
        component: &ComponentObject,
    ) -> FlyResult<Self> {
        Ok(Self {
            path: path.to_string(),
            component_id: component.id.clone(),
            kind,
            content_hash: stable_hash(component)?,
        })
    }
}

/// Components required by a page document.
///
/// Compatibility is owned by the providing module. The landing payload deliberately carries no
/// independent schema version: module semver is the only version boundary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComponentRegistryContract {
    pub component_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComponentRegistryManifest {
    #[serde(default)]
    pub components: Vec<ComponentRegistryContract>,
}

impl ComponentRegistryManifest {
    pub fn for_document(document: &ProjectDocument, registries: &RegistrySet) -> Self {
        let mut components = BTreeMap::<String, ComponentRegistryContract>::new();
        document.project().visit_components(|component, _, _| {
            let component_type = component.component_type().to_string();
            let contract = registries
                .components
                .get(&component_type)
                .map(|definition| ComponentRegistryContract {
                    component_type: component_type.clone(),
                    provider: Some(definition.provider.clone()),
                })
                .unwrap_or_else(|| ComponentRegistryContract {
                    component_type: component_type.clone(),
                    provider: component.provider.clone(),
                });
            components.entry(component_type).or_insert(contract);
        });
        Self {
            components: components.into_values().collect(),
        }
    }

    pub fn compatibility_with(&self, registries: &RegistrySet) -> RegistryCompatibilityReport {
        let mut issues = Vec::new();
        for required in &self.components {
            let Some(available) = registries.components.get(&required.component_type) else {
                issues.push(RegistryCompatibilityIssue {
                    component_type: required.component_type.clone(),
                    kind: RegistryCompatibilityIssueKind::MissingComponent,
                    expected: required.provider.clone(),
                    actual: None,
                });
                continue;
            };
            if required
                .provider
                .as_deref()
                .is_some_and(|provider| provider != available.provider.as_str())
            {
                issues.push(RegistryCompatibilityIssue {
                    component_type: required.component_type.clone(),
                    kind: RegistryCompatibilityIssueKind::ProviderMismatch,
                    expected: required.provider.clone(),
                    actual: Some(available.provider.clone()),
                });
            }
        }
        RegistryCompatibilityReport {
            compatible: issues.is_empty(),
            issues,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RegistryCompatibilityIssueKind {
    MissingComponent,
    ProviderMismatch,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegistryCompatibilityIssue {
    pub component_type: String,
    pub kind: RegistryCompatibilityIssueKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegistryCompatibilityReport {
    pub compatible: bool,
    #[serde(default)]
    pub issues: Vec<RegistryCompatibilityIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LandingRendererManifest {
    pub id: String,
    pub release: String,
}

impl LandingRendererManifest {
    pub fn new(id: impl Into<String>, release: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            release: release.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LandingRenderedPage {
    pub page_index: usize,
    pub page_id: Option<String>,
    pub slug: Option<String>,
    pub head: PageHead,
    pub document_html: String,
    pub body_html: String,
    pub css: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StaticLandingBuildIdentity {
    pub source_hash: String,
    pub renderer: LandingRendererManifest,
    pub registry_hash: String,
    pub render_policy_hash: String,
    pub build_hash: String,
}

impl StaticLandingBuildIdentity {
    /// Capture the exact native compiler inputs independently of rendering. This is evidence,
    /// not a grant to publish or proof that the source was accepted.
    pub fn capture(
        document: &ProjectDocument,
        renderer: LandingRendererManifest,
        registry: &ComponentRegistryManifest,
        render_policy: &RenderPolicy,
    ) -> FlyResult<Self> {
        validate_renderer_manifest(&renderer)?;
        let source_hash = stable_hash(document)?;
        let registry_hash = stable_hash(registry)?;
        let render_policy_hash = stable_hash(render_policy)?;
        let build_hash =
            stable_hash(&(&source_hash, &renderer, &registry_hash, &render_policy_hash))?;
        Ok(Self {
            source_hash,
            renderer,
            registry_hash,
            render_policy_hash,
            build_hash,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StaticLandingPage {
    pub page_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    pub head: PageHead,
    pub document_html: String,
    pub body_html: String,
    pub css: String,
    pub content_hash: String,
    #[serde(default)]
    pub landing_sections: Vec<LandingSectionSnapshot>,
}

impl StaticLandingPage {
    pub fn from_rendered(
        rendered: LandingRenderedPage,
        landing_sections: Vec<LandingSectionSnapshot>,
    ) -> Self {
        let content_hash = sha256_hex(rendered.document_html.as_bytes());
        Self {
            page_index: rendered.page_index,
            page_id: rendered.page_id,
            slug: rendered.slug,
            head: rendered.head,
            document_html: rendered.document_html,
            body_html: rendered.body_html,
            css: rendered.css,
            content_hash,
            landing_sections,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StaticLandingArtifact {
    pub identity: StaticLandingBuildIdentity,
    pub artifact_hash: String,
    pub registry: ComponentRegistryManifest,
    pub pages: Vec<StaticLandingPage>,
}

impl StaticLandingArtifact {
    /// Assemble an already rendered artifact; verification recomputes the same digests.
    pub fn from_pages(
        identity: StaticLandingBuildIdentity,
        registry: ComponentRegistryManifest,
        pages: Vec<StaticLandingPage>,
    ) -> FlyResult<Self> {
        let artifact_hash = stable_hash(&(&identity, &registry, &pages))?;
        let artifact = Self {
            identity,
            artifact_hash,
            registry,
            pages,
        };
        artifact.verify_integrity()?;
        Ok(artifact)
    }

    pub fn verify_integrity(&self) -> FlyResult<()> {
        validate_renderer_manifest(&self.identity.renderer)?;
        if self.pages.is_empty() {
            return Err(FlyError::Encode(
                "static landing artifact must contain at least one page".to_string(),
            ));
        }
        let registry_hash = stable_hash(&self.registry)?;
        if registry_hash != self.identity.registry_hash {
            return Err(FlyError::Encode(
                "static landing registry hash does not match the artifact identity".to_string(),
            ));
        }
        let build_hash = stable_hash(&(
            &self.identity.source_hash,
            &self.identity.renderer,
            &self.identity.registry_hash,
            &self.identity.render_policy_hash,
        ))?;
        if build_hash != self.identity.build_hash {
            return Err(FlyError::Encode(
                "static landing build hash does not match the artifact identity".to_string(),
            ));
        }
        for page in &self.pages {
            let content_hash = sha256_hex(page.document_html.as_bytes());
            if content_hash != page.content_hash {
                return Err(FlyError::Encode(format!(
                    "static landing page {} content hash mismatch",
                    page.page_index
                )));
            }
        }
        let artifact_hash = stable_hash(&(&self.identity, &self.registry, &self.pages))?;
        if artifact_hash != self.artifact_hash {
            return Err(FlyError::Encode(
                "static landing artifact hash mismatch".to_string(),
            ));
        }
        Ok(())
    }
}

pub type LandingProjectResult<T> = Result<T, LandingProjectError>;

#[derive(Debug, thiserror::Error)]
pub enum LandingProjectError {
    #[error("page-builder project validation failed")]
    Validation {
        diagnostics: Vec<ValidationDiagnostic>,
    },
    #[error("page-builder landing property contract is invalid ({issue_count} issue(s))")]
    PropertyContractInvalid { issue_count: usize },
    #[error("page-builder component registry is incompatible ({issue_count} issue(s))")]
    RegistryIncompatible { issue_count: usize },
    #[error("page-builder static publish is not ready: {blocking_codes:?}")]
    PublishNotReady { blocking_codes: Vec<String> },
    #[error(transparent)]
    Fly(#[from] FlyError),
}

fn validate_renderer_manifest(manifest: &LandingRendererManifest) -> FlyResult<()> {
    if manifest.id.trim().is_empty() || manifest.release.trim().is_empty() {
        return Err(FlyError::Encode(
            "landing renderer id and release must not be empty".to_string(),
        ));
    }
    Ok(())
}

fn stable_hash(value: &impl Serialize) -> FlyResult<String> {
    let bytes = serde_json::to_vec(value).map_err(|error| FlyError::Encode(error.to_string()))?;
    Ok(sha256_hex(&bytes))
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
