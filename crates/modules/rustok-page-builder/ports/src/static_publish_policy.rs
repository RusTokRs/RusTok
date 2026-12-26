//! Canonical portable static-publish policy manifest, diagnostics and evidence.
//! Actual document admission runs in the native owner; a policy hash is not a validation receipt.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const PAGE_BUILDER_STATIC_PUBLISH_POLICY_FORMAT: &str =
    "page_builder_static_publish_policy_v14";

const ALLOWED_TAGS: &[&str] = &[
    "a",
    "article",
    "aside",
    "audio",
    "blockquote",
    "br",
    "button",
    "div",
    "em",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "img",
    "input",
    "label",
    "li",
    "main",
    "nav",
    "ol",
    "option",
    "p",
    "picture",
    "section",
    "select",
    "small",
    "source",
    "span",
    "strong",
    "textarea",
    "ul",
    "video",
];

// Fly's built-in `link` component is intentionally not listed: it renders as a safe `<a>`.
const DANGEROUS_COMPONENT_TYPES: &[&str] = &[
    "applet",
    "base",
    "embed",
    "iframe",
    "meta",
    "object",
    "script",
    "style",
    "template",
    // Fly embed blocks render a sandboxed provider iframe, which the static renderer
    // cannot express within its tag allow-list. They are refused explicitly here and
    // must be published through a dynamic (storefront/SSR) route instead of being
    // silently degraded or leaking an unsandboxed iframe into static HTML.
    "fly_embed",
];

const FORBIDDEN_ATTRIBUTES: &[&str] = &["background", "ping", "srcdoc", "style", "xlink:href"];

/// `srcset` is deliberately absent from [`FORBIDDEN_ATTRIBUTES`]: responsive image
/// candidates are validated per URL by the native srcset validator, with exactly the rule this
/// policy applies to image `src` values minus `data:` payloads (their base64 bodies
/// collide with the candidate comma grammar). A blanket ban would refuse the same
/// image that `src` accepts — the incoherence this policy already refused for CSS
/// references. The validators still honour a `forbidden_attributes` list that names
/// `"srcset"` (covered by tests), but no runtime path supplies one: see
/// [`PageBuilderStaticPublishPolicy`].
const URL_ATTRIBUTES: &[&str] = &[
    "action",
    "cite",
    "formaction",
    "href",
    "poster",
    "src",
    "usemap",
];

const ALLOWED_DATA_IMAGE_PREFIXES: &[&str] = &[
    "data:image/avif;base64,",
    "data:image/gif;base64,",
    "data:image/jpeg;base64,",
    "data:image/png;base64,",
    "data:image/webp;base64,",
];

/// CSS tokens refused in a published static landing.
///
/// `url(` is deliberately **not** listed. A blanket ban looked like a "published landings must be
/// self-contained" rule, but this policy already permits `https://` and relative URLs for
/// resource attributes (see the resource URL kind and the image-resource URL kind), so the same
/// image was accepted through `src` and refused through `background-image`. That is not a
/// stricter policy, it is an incoherent one — and it surfaced as a late, confusing publish
/// failure after the author had already seen the background render in the editor.
///
/// References are validated per URL: url() resources use
/// [`strip_validated_css_urls`], while quoted image(), src(), and image-set() candidates use
/// Fly's shared CSS scanner. Both paths apply this policy's image-resource URL rule. Everything
/// listed below has no legitimate use in a declaration and stays banned outright.
///
/// The validators still honour a `forbidden_css_tokens` list that names `"url("` (covered by
/// tests), but no runtime path supplies one: see [`PageBuilderStaticPublishPolicy`].
const FORBIDDEN_CSS_TOKENS: &[&str] = &[
    "-moz-binding",
    "@import",
    "behavior:",
    "data:",
    "expression(",
    "javascript:",
];

/// The static publish policy: limits and allow/deny lists applied to a project before it
/// becomes a public artifact.
///
/// This is a fixed, compile-time contract, **not** operator configuration. Publication always
/// runs [`PageBuilderStaticPublishPolicy::default`] — the native static-publish validator
/// takes no policy argument, and [`PageBuilderStaticPublishPolicyEvidence::verify_integrity`]
/// accepts only the hash of that default — so there is no setting, file or environment
/// variable through which a deployment can loosen or tighten it. Changing the policy means
/// changing the canonical constants in this package, which changes the policy hash and therefore
/// requires re-publication of existing artifacts.
///
/// The fields are public so the hash covers every rule and so the validators can be
/// unit-tested against non-default values; those values never reach a publication.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageBuilderStaticPublishPolicy {
    pub format: String,
    pub max_url_bytes: usize,
    pub max_attribute_name_bytes: usize,
    pub max_attribute_value_bytes: usize,
    pub max_css_property_bytes: usize,
    pub max_css_value_bytes: usize,
    pub max_content_bytes: usize,
    pub max_media_query_bytes: usize,
    pub max_srcset_candidates: usize,
    pub max_sizes_entries: usize,
    pub allowed_tags: Vec<String>,
    pub dangerous_component_types: Vec<String>,
    pub forbidden_attributes: Vec<String>,
    pub url_attributes: Vec<String>,
    pub allowed_data_image_prefixes: Vec<String>,
    pub forbidden_css_tokens: Vec<String>,
}

impl Default for PageBuilderStaticPublishPolicy {
    fn default() -> Self {
        Self {
            format: PAGE_BUILDER_STATIC_PUBLISH_POLICY_FORMAT.to_string(),
            max_url_bytes: 2_048,
            max_attribute_name_bytes: 128,
            max_attribute_value_bytes: 16 * 1_024,
            max_css_property_bytes: 128,
            max_css_value_bytes: 16 * 1_024,
            max_content_bytes: 1024 * 1024,
            max_media_query_bytes: 256,
            max_srcset_candidates: 16,
            max_sizes_entries: 16,
            allowed_tags: strings(ALLOWED_TAGS),
            dangerous_component_types: strings(DANGEROUS_COMPONENT_TYPES),
            forbidden_attributes: strings(FORBIDDEN_ATTRIBUTES),
            url_attributes: strings(URL_ATTRIBUTES),
            allowed_data_image_prefixes: strings(ALLOWED_DATA_IMAGE_PREFIXES),
            forbidden_css_tokens: strings(FORBIDDEN_CSS_TOKENS),
        }
    }
}

impl PageBuilderStaticPublishPolicy {
    pub fn verify_integrity(&self) -> Result<(), PageBuilderStaticPublishPolicyError> {
        if self.format != PAGE_BUILDER_STATIC_PUBLISH_POLICY_FORMAT {
            return Err(PageBuilderStaticPublishPolicyError::Integrity(
                "unsupported static publish policy format".to_string(),
            ));
        }
        if self.max_url_bytes == 0
            || self.max_attribute_name_bytes == 0
            || self.max_attribute_value_bytes == 0
            || self.max_css_property_bytes == 0
            || self.max_css_value_bytes == 0
            || self.max_content_bytes == 0
            || self.max_media_query_bytes == 0
            || self.max_srcset_candidates == 0
            || self.max_sizes_entries == 0
        {
            return Err(PageBuilderStaticPublishPolicyError::Integrity(
                "static publish policy limits must be positive".to_string(),
            ));
        }
        require_normalized_unique(&self.allowed_tags, "allowed_tags")?;
        require_normalized_unique(&self.dangerous_component_types, "dangerous_component_types")?;
        require_normalized_unique(&self.forbidden_attributes, "forbidden_attributes")?;
        require_normalized_unique(&self.url_attributes, "url_attributes")?;
        require_normalized_unique(
            &self.allowed_data_image_prefixes,
            "allowed_data_image_prefixes",
        )?;
        require_normalized_unique(&self.forbidden_css_tokens, "forbidden_css_tokens")?;
        for attribute in &self.url_attributes {
            if StaticPublishUrlKind::for_attribute(attribute).is_none() {
                return Err(PageBuilderStaticPublishPolicyError::Integrity(format!(
                    "static publish policy URL attribute `{attribute}` has no URL kind"
                )));
            }
        }
        Ok(())
    }

    pub fn policy_hash(&self) -> Result<String, PageBuilderStaticPublishPolicyError> {
        self.verify_integrity()?;
        stable_hash(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageBuilderStaticPublishPolicyEvidence {
    pub format: String,
    pub policy_hash: String,
}

impl PageBuilderStaticPublishPolicyEvidence {
    pub fn verify_integrity(&self) -> Result<(), PageBuilderStaticPublishPolicyError> {
        let policy = PageBuilderStaticPublishPolicy::default();
        if self.format != policy.format {
            return Err(PageBuilderStaticPublishPolicyError::Integrity(
                "static publish policy evidence format mismatch".to_string(),
            ));
        }
        if !is_sha256(&self.policy_hash) || self.policy_hash != policy.policy_hash()? {
            return Err(PageBuilderStaticPublishPolicyError::Integrity(
                "static publish policy evidence hash mismatch".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageBuilderStaticPublishPolicyDiagnostic {
    pub code: String,
    pub path: String,
    pub message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum PageBuilderStaticPublishPolicyError {
    #[error("static publish policy encoding failed: {0}")]
    Encode(String),
    #[error("static publish policy integrity failed: {0}")]
    Integrity(String),
    #[error("static publish policy rejected project")]
    Rejected {
        diagnostics: Vec<PageBuilderStaticPublishPolicyDiagnostic>,
    },
}

impl PageBuilderStaticPublishPolicyError {
    pub fn diagnostics(&self) -> &[PageBuilderStaticPublishPolicyDiagnostic] {
        match self {
            Self::Rejected { diagnostics } => diagnostics,
            Self::Encode(_) | Self::Integrity(_) => &[],
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum StaticPublishUrlKind {
    Navigation,
    Resource,
    ResourceImage,
    FormAction,
    Canonical,
    HeadCanonical,
    HeadImage,
    Fragment,
}

impl StaticPublishUrlKind {
    pub fn for_attribute(attribute: &str) -> Option<Self> {
        match attribute {
            "href" => Some(Self::Navigation),
            "src" | "poster" => Some(Self::ResourceImage),
            "action" | "formaction" => Some(Self::FormAction),
            "cite" => Some(Self::Canonical),
            "usemap" => Some(Self::Fragment),
            _ => None,
        }
    }
}

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

fn require_normalized_unique(
    values: &[String],
    field: &str,
) -> Result<(), PageBuilderStaticPublishPolicyError> {
    let mut seen = BTreeSet::new();
    for value in values {
        if value.is_empty() || value != &value.trim().to_ascii_lowercase() {
            return Err(PageBuilderStaticPublishPolicyError::Integrity(format!(
                "static publish policy `{field}` contains a non-normalized value"
            )));
        }
        if !seen.insert(value.as_str()) {
            return Err(PageBuilderStaticPublishPolicyError::Integrity(format!(
                "static publish policy `{field}` contains a duplicate value"
            )));
        }
    }
    Ok(())
}

fn stable_hash(value: &impl Serialize) -> Result<String, PageBuilderStaticPublishPolicyError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| PageBuilderStaticPublishPolicyError::Encode(error.to_string()))?;
    Ok(hex_sha256(&bytes))
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
