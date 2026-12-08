use crate::safe_url::{self, UrlAttributeKind, UrlPolicy};
use crate::style_rule::{class_rule_selector, safe_media_query};
use crate::{
    AssetCatalog, AssetPolicy, PageMetadata, ProjectDocument, RegistrySet, StyleRuleCatalog,
    StyleRuleScope, normalize_slug, validate_runtime_extensions,
};
use crate::{
    ComponentChildren, ComponentIndex, ComponentNode, ComponentObject, EmbedProviderRegistry,
    FLY_SYMBOLS_FIELD,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ValidationSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ValidationDiagnostic {
    pub severity: ValidationSeverity,
    pub code: String,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct ValidationReport {
    pub diagnostics: Vec<ValidationDiagnostic>,
    pub node_count: usize,
    pub maximum_depth: usize,
    pub page_count: usize,
    pub asset_count: usize,
    pub style_rule_count: usize,
    /// Components that could not be parsed into the typed model.
    ///
    /// Additive field: `#[serde(default)]` so older serialized reports still deserialize.
    #[serde(default)]
    pub opaque_component_count: usize,
}

impl ValidationReport {
    pub fn is_valid(&self) -> bool {
        !self
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.severity == ValidationSeverity::Error)
    }

    pub fn errors(&self) -> impl Iterator<Item = &ValidationDiagnostic> {
        self.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == ValidationSeverity::Error)
    }

    pub fn warnings(&self) -> impl Iterator<Item = &ValidationDiagnostic> {
        self.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == ValidationSeverity::Warning)
    }
}

/// Default ceiling on components in one project.
///
/// Chosen as a resource bound, not a product limit: validation and rendering are linear in node
/// count but every editor command re-walks the tree, so a project an order of magnitude larger
/// than this degrades the editing experience long before it breaks correctness. Raise it via
/// [`ValidationLimits`] rather than editing this constant.
pub const DEFAULT_MAXIMUM_NODES: usize = 10_000;

/// Default ceiling on component nesting depth.
///
/// Deliberately far below [`crate::MAXIMUM_DECODE_DEPTH`] (which guards the JSON parser against
/// stack exhaustion). This one is a *document* limit: real layouts nest tens of levels at most,
/// so anything deeper is a sign of a generated or hostile document.
pub const DEFAULT_MAXIMUM_DEPTH: usize = 64;

/// Default ceiling on pages, assets and style rules in one project.
/// These are separate from the component-node budget because empty pages and opaque
/// provider collections still consume memory and traversal time.
pub const DEFAULT_MAXIMUM_PAGES: usize = 10_000;
pub const DEFAULT_MAXIMUM_ASSETS: usize = 10_000;
pub const DEFAULT_MAXIMUM_STYLE_RULES: usize = 10_000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValidationLimits {
    pub maximum_nodes: usize,
    pub maximum_depth: usize,
}

impl Default for ValidationLimits {
    fn default() -> Self {
        Self {
            maximum_nodes: DEFAULT_MAXIMUM_NODES,
            maximum_depth: DEFAULT_MAXIMUM_DEPTH,
        }
    }
}

pub fn validate_project(
    document: &ProjectDocument,
    registries: &RegistrySet,
    limits: ValidationLimits,
) -> ValidationReport {
    let embeds = EmbedProviderRegistry::with_builtins();
    validate_project_with_embed_registry(document, registries, limits, &embeds)
}

/// Validate the authored page tree before cloning a portable blueprint.
/// Shared sections are left unresolved and no host provider policy is applied.
pub fn validate_source_structure(
    document: &ProjectDocument,
    limits: ValidationLimits,
) -> ValidationReport {
    let mut report = validate_page_structure(document);
    if report.page_count <= DEFAULT_MAXIMUM_PAGES {
        validate_components(document, None, limits, &mut report);
        validate_node_budget(limits, &mut report);
    }
    report
}

/// Validate a project with the host's embed-provider catalog.
pub fn validate_project_with_embed_registry(
    document: &ProjectDocument,
    registries: &RegistrySet,
    limits: ValidationLimits,
    embeds: &EmbedProviderRegistry,
) -> ValidationReport {
    let mut report = validate_page_structure(document);
    if report.page_count > DEFAULT_MAXIMUM_PAGES {
        return report;
    }
    if document.project().assets.len() > DEFAULT_MAXIMUM_ASSETS {
        report.asset_count = document.project().assets.len();
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "maximum_assets_exceeded",
            "assets",
            format!(
                "project contains {} assets, exceeding maximum {}",
                report.asset_count, DEFAULT_MAXIMUM_ASSETS
            ),
        ));
        return report;
    }
    if document.project().styles.len() > DEFAULT_MAXIMUM_STYLE_RULES {
        report.style_rule_count = document.project().styles.len();
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "maximum_style_rules_exceeded",
            "styles",
            format!(
                "project contains {} style rules, exceeding maximum {}",
                report.style_rule_count, DEFAULT_MAXIMUM_STYLE_RULES
            ),
        ));
        return report;
    }

    let resolved_document = if crate::document_has_symbol_instances(document) {
        match crate::resolve_symbol_instances(document) {
            Ok(resolved) => Some(resolved),
            Err(error) => {
                if let Some(diagnostic) = symbol_materialization_diagnostic(&error) {
                    report.diagnostics.push(diagnostic);
                }
                None
            }
        }
    } else {
        None
    };
    let effective_document = resolved_document.as_ref().unwrap_or(document);

    // Reuses the document-resident index if already built, avoiding a redundant tree walk.
    let index = effective_document.component_index();
    validate_theme_tokens(effective_document, &mut report);
    // Validate the effective page tree: shared symbols are materialized before publish too.
    validate_components(
        effective_document,
        Some((registries, embeds)),
        limits,
        &mut report,
    );
    validate_assets(effective_document, &mut report);
    validate_style_rules(effective_document, index, &mut report);
    validate_symbols(document, registries, embeds, limits, &mut report);

    validate_node_budget(limits, &mut report);
    report
        .diagnostics
        .extend(validate_runtime_extensions(effective_document));
    deduplicate_diagnostics(&mut report.diagnostics);
    report
}

fn validate_node_budget(limits: ValidationLimits, report: &mut ValidationReport) {
    if report.node_count > limits.maximum_nodes {
        report.diagnostics.push(ValidationDiagnostic {
            severity: ValidationSeverity::Error,
            code: "maximum_nodes_exceeded".to_string(),
            path: "project".to_string(),
            message: format!(
                "project contains {} components, exceeding configured maximum {}",
                report.node_count, limits.maximum_nodes
            ),
        });
    }
}

/// Validate a patched component against the complete current project.
///
/// The baseline report is not proof of the new document's cross-component
/// invariants. Until a dependency-complete incremental validator exists, use
/// the canonical project validator. Returns `None` if the component is absent.
pub fn validate_patch_incremental(
    document: &ProjectDocument,
    component_id: &str,
    previous_report: &ValidationReport,
    registries: &RegistrySet,
    limits: ValidationLimits,
) -> Option<ValidationReport> {
    let embeds = EmbedProviderRegistry::with_builtins();
    validate_patch_incremental_with_embed_registry(
        document,
        component_id,
        previous_report,
        registries,
        limits,
        &embeds,
    )
}

/// Validate a patched project using the host embed catalog.
/// The baseline is retained in the public call contract, not trusted as evidence.
pub fn validate_patch_incremental_with_embed_registry(
    document: &ProjectDocument,
    component_id: &str,
    _previous_report: &ValidationReport,
    registries: &RegistrySet,
    limits: ValidationLimits,
    embeds: &EmbedProviderRegistry,
) -> Option<ValidationReport> {
    document.component(component_id)?;
    Some(validate_project_with_embed_registry(
        document, registries, limits, embeds,
    ))
}

/// Design tokens are project-level data: one malformed token fails the whole theme
/// (fail-closed at render), so validation reports it once, at the project path.
fn validate_theme_tokens(document: &ProjectDocument, report: &mut ValidationReport) {
    if let Err(message) = crate::theme::decode_theme_tokens(document) {
        report.diagnostics.push(ValidationDiagnostic {
            severity: ValidationSeverity::Error,
            code: "theme_token_invalid".to_string(),
            path: "project.flyTheme".to_string(),
            message,
        });
    }
}

/// Validate the page list, navigation identity, editable roots, and page metadata
/// without materializing shared sections or consulting a component registry.
fn validate_page_structure(document: &ProjectDocument) -> ValidationReport {
    let mut report = ValidationReport {
        page_count: document.project().pages.len(),
        ..ValidationReport::default()
    };
    if report.page_count > DEFAULT_MAXIMUM_PAGES {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "maximum_pages_exceeded",
            "pages",
            format!(
                "project contains {} pages, exceeding maximum {}",
                report.page_count, DEFAULT_MAXIMUM_PAGES
            ),
        ));
        return report;
    }
    if document.project().pages.is_empty() {
        report.diagnostics.push(ValidationDiagnostic {
            severity: ValidationSeverity::Error,
            code: "missing_pages".to_string(),
            path: "pages".to_string(),
            message: "project must contain at least one page".to_string(),
        });
        return report;
    }

    let mut page_ids = BTreeSet::new();
    for (index, page) in document.project().pages.iter().enumerate() {
        let path = format!("pages[{index}]");
        match page.id.as_deref() {
            Some(id) if id.trim().is_empty() => report.diagnostics.push(diagnostic(
                ValidationSeverity::Warning,
                "empty_page_id",
                format!("{path}.id"),
                "page id is empty; stable navigation should use a non-empty id",
            )),
            Some(id) if !page_ids.insert(id.to_string()) => report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "duplicate_page_id",
                format!("{path}.id"),
                format!("page id `{id}` is duplicated"),
            )),
            Some(id) => {
                if let Err(reason) = validate_identifier(id) {
                    report.diagnostics.push(diagnostic(
                        ValidationSeverity::Error,
                        "invalid_page_id",
                        format!("{path}.id"),
                        format!("page id `{id}` is not a valid identifier: {reason}"),
                    ));
                }
            }
            None => report.diagnostics.push(diagnostic(
                ValidationSeverity::Warning,
                "missing_page_id",
                format!("{path}.id"),
                "page has no stable id",
            )),
        }

        if page.component.is_none() {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "missing_page_root",
                format!("{path}.component"),
                "page does not contain an editable root component",
            ));
        }

        let metadata = PageMetadata::from_page(page);
        validate_page_metadata(&metadata, &path, &mut report);
    }
    report
}

fn validate_page_metadata(metadata: &PageMetadata, page_path: &str, report: &mut ValidationReport) {
    if metadata
        .title
        .as_deref()
        .is_some_and(|title| title.chars().count() > 70)
    {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Warning,
            "seo_title_too_long",
            format!("{page_path}.flyPageMeta.title"),
            "SEO title is longer than 70 characters",
        ));
    }
    if metadata
        .description
        .as_deref()
        .is_some_and(|description| description.chars().count() > 180)
    {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Warning,
            "seo_description_too_long",
            format!("{page_path}.flyPageMeta.description"),
            "SEO description is longer than 180 characters",
        ));
    }
    if let Some(slug) = metadata.slug.as_deref() {
        let normalized = normalize_slug(slug.to_string());
        if normalized != slug {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Warning,
                "non_normalized_page_slug",
                format!("{page_path}.flyPageMeta.slug"),
                format!("page slug should be normalized as `{normalized}`"),
            ));
        }
    }
    for (field, value, allow_data_image) in [
        ("canonical_url", metadata.canonical_url.as_deref(), false),
        (
            "open_graph_image",
            metadata.open_graph_image.as_deref(),
            true,
        ),
        ("twitter_image", metadata.twitter_image.as_deref(), true),
    ] {
        if value.is_some_and(|value| !metadata_url_allowed(value, allow_data_image)) {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Warning,
                "invalid_page_metadata_url",
                format!("{page_path}.flyPageMeta.{field}"),
                format!("metadata field `{field}` contains an unsupported URL"),
            ));
        }
    }
}

/// Longest identifier Fly will accept for a page or component.
pub const MAXIMUM_IDENTIFIER_LENGTH: usize = 128;

/// Check that an authored identifier is inert everywhere Fly interpolates it.
///
/// Page and component ids are not just map keys: they are emitted into HTML attributes, into CSS
/// attribute selectors inside a raw `<style>` element, and into diagnostic paths. Escaping at each
/// of those sinks is the primary defence, but an allow-listed charset is what keeps a single
/// missed sink from becoming an injection. The charset matches what GrapesJS itself produces.
pub fn validate_identifier(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("identifier is empty".to_string());
    }
    if id.len() > MAXIMUM_IDENTIFIER_LENGTH {
        return Err(format!(
            "identifier is {} bytes, exceeding the maximum of {MAXIMUM_IDENTIFIER_LENGTH}",
            id.len()
        ));
    }
    if let Some(character) = id.chars().find(|character| {
        !(character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.' | ':'))
    }) {
        return Err(format!(
            "character `{character}` is not allowed; use ASCII letters, digits, `-`, `_`, `.` or `:`"
        ));
    }
    Ok(())
}

/// Count and check an opaque component and anything nested under it.
///
/// Recursion is bounded: [`crate::MAXIMUM_DECODE_DEPTH`] already rejected deeper payloads at
/// decode time, so this cannot be driven into a stack overflow by input.
fn walk_opaque_value(
    value: &Value,
    depth: usize,
    path: &str,
    limits: ValidationLimits,
    document_kind: crate::DocumentKind,
    ids: &mut BTreeSet<String>,
    slot_count: &mut usize,
    report: &mut ValidationReport,
) {
    // Whatever shape it has, an opaque component occupies a node and must count toward the budget.
    report.node_count += 1;
    report.maximum_depth = report.maximum_depth.max(depth);

    if depth > limits.maximum_depth {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "maximum_depth_exceeded",
            path,
            format!(
                "component depth {depth} exceeds configured maximum {}",
                limits.maximum_depth
            ),
        ));
    }

    let Some(object) = value.as_object() else {
        return;
    };

    if let Some(component_type) = object.get("type").and_then(Value::as_str)
        && component_type == "page_content_slot"
    {
        *slot_count += 1;
        if document_kind != crate::DocumentKind::LayoutTemplate {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "forbidden_page_content_slot",
                path,
                "page_content_slot is only allowed inside layout templates",
            ));
        }
        let has_children = object
            .get("components")
            .is_some_and(|children| match children {
                Value::Array(children) => !children.is_empty(),
                Value::Null => false,
                _ => true,
            });
        if has_children {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "page_content_slot_cannot_have_children",
                path,
                "page_content_slot cannot contain child components in persisted state",
            ));
        }
    }

    if let Some(raw_id) = object.get("id") {
        if let Some(id) = raw_id.as_str() {
            if !ids.insert(id.to_string()) {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Error,
                    "duplicate_component_id",
                    path,
                    format!("component id `{id}` is duplicated"),
                ));
            } else if let Err(reason) = validate_identifier(id) {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Error,
                    "invalid_component_id",
                    format!("{path}.id"),
                    format!("component id `{id}` is not a valid identifier: {reason}"),
                ));
            }
        } else {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "invalid_component_id",
                format!("{path}.id"),
                "component id must be a string when present",
            ));
        }
    }

    if let Some(children) = object.get("components") {
        if let Some(children) = children.as_array() {
            for (index, child) in children.iter().enumerate() {
                walk_opaque_value(
                    child,
                    depth + 1,
                    &format!("{path}.components[{index}]"),
                    limits,
                    document_kind,
                    ids,
                    slot_count,
                    report,
                );
            }
        } else if !children.is_null() {
            walk_opaque_value(
                children,
                depth + 1,
                &format!("{path}.components"),
                limits,
                document_kind,
                ids,
                slot_count,
                report,
            );
        }
    }
}

/// Walk every component once, applying every per-component check.
///
/// This used to be four separate traversals of the same tree: `ComponentIndex::build`,
/// `visit_components` for the typed checks, a second walk for opaque nodes, and
/// `validate_component_public_urls` for URL attributes. Three of them are folded together here;
/// the index is still built separately because `validate_style_rules` needs it before this runs.
fn validate_components(
    document: &ProjectDocument,
    providers: Option<(&RegistrySet, &EmbedProviderRegistry)>,
    limits: ValidationLimits,
    report: &mut ValidationReport,
) {
    let mut ids = BTreeSet::new();
    let document_kind = document.document_kind();
    let mut slot_count = 0;
    for (page_index, page) in document.project().pages.iter().enumerate() {
        let Some(root) = page.component.as_ref() else {
            continue;
        };
        walk_component(
            root,
            0,
            &format!("pages[{page_index}].component"),
            providers,
            limits,
            document_kind,
            &mut ids,
            &mut slot_count,
            report,
        );
    }

    if document_kind == crate::DocumentKind::LayoutTemplate {
        if slot_count == 0 {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "layout_template_missing_content_slot",
                "project",
                "layout template must contain exactly one page_content_slot",
            ));
        } else if slot_count > 1 {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "layout_template_multiple_content_slots",
                "project",
                format!(
                    "layout template cannot contain more than one page_content_slot, found {slot_count}"
                ),
            ));
        }
    }
}

fn walk_component(
    node: &ComponentNode,
    depth: usize,
    path: &str,
    providers: Option<(&RegistrySet, &EmbedProviderRegistry)>,
    limits: ValidationLimits,
    document_kind: crate::DocumentKind,
    ids: &mut BTreeSet<String>,
    slot_count: &mut usize,
    report: &mut ValidationReport,
) {
    let component = match node {
        ComponentNode::Object(component) => component,
        ComponentNode::Opaque(value) => {
            // `Opaque` is retained on purpose — lossless round-tripping of unknown providers is
            // the point of the codec — so validation descends into the raw JSON instead of
            // skipping it, which is what used to let an opaque subtree evade the limits.
            report.opaque_component_count += 1;
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Warning,
                "opaque_component",
                path,
                "component does not match the typed model and is preserved verbatim; it is \
                 checked for ids, depth and node count but not for provider or child rules",
            ));
            walk_opaque_value(
                value,
                depth,
                path,
                limits,
                document_kind,
                ids,
                slot_count,
                report,
            );
            return;
        }
    };

    report.node_count += 1;
    report.maximum_depth = report.maximum_depth.max(depth);

    let component_type = component.component_type();
    if component_type == "page_content_slot" {
        *slot_count += 1;
        if document_kind != crate::DocumentKind::LayoutTemplate {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "forbidden_page_content_slot",
                path,
                "page_content_slot is only allowed inside layout templates",
            ));
        }
        if !component.components.is_empty() {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "page_content_slot_cannot_have_children",
                path,
                "page_content_slot cannot contain child components in persisted state",
            ));
        }
    }

    match component.id.as_deref() {
        Some(id) if !ids.insert(id.to_string()) => report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "duplicate_component_id",
            path,
            format!("component id `{id}` is duplicated"),
        )),
        Some(id) => {
            if let Err(reason) = validate_identifier(id) {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Error,
                    "invalid_component_id",
                    format!("{path}.id"),
                    format!("component id `{id}` is not a valid identifier: {reason}"),
                ));
            }
        }
        None => report.diagnostics.push(diagnostic(
            ValidationSeverity::Warning,
            "missing_component_id",
            path,
            "component has no stable id; Fly will assign one before mutation",
        )),
    }

    if depth > limits.maximum_depth {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "maximum_depth_exceeded",
            path,
            format!(
                "component depth {depth} exceeds configured maximum {}",
                limits.maximum_depth
            ),
        ));
    }

    if let Some((registries, embeds)) = providers {
        validate_component_content(component, path, registries, embeds, report);
    }

    // A *child list* can be opaque too (`ComponentChildren::Opaque`), and `children()` reports it
    // as empty — a second blind spot of the same kind as an opaque node.
    if let ComponentChildren::Opaque(value) = &component.components
        && !value.is_null()
    {
        report.opaque_component_count += 1;
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Warning,
            "opaque_component_children",
            format!("{path}.components"),
            "child list does not match the typed model and is preserved verbatim; it is checked \
             for ids, depth and node count but not for child rules",
        ));
        if let Some(children) = value.as_array() {
            for (index, child) in children.iter().enumerate() {
                walk_opaque_value(
                    child,
                    depth + 1,
                    &format!("{path}.components[{index}]"),
                    limits,
                    document_kind,
                    ids,
                    slot_count,
                    report,
                );
            }
        } else {
            walk_opaque_value(
                value,
                depth + 1,
                &format!("{path}.components"),
                limits,
                document_kind,
                ids,
                slot_count,
                report,
            );
        }
    }

    for (index, child) in component.children().iter().enumerate() {
        walk_component(
            child,
            depth + 1,
            &format!("{path}.components[{index}]"),
            providers,
            limits,
            document_kind,
            ids,
            slot_count,
            report,
        );
    }
}

fn validate_component_content(
    component: &ComponentObject,
    path: &str,
    registries: &RegistrySet,
    embeds: &EmbedProviderRegistry,
    report: &mut ValidationReport,
) {
    let component_type = component.component_type();
    let component_type_registered = registries.components.contains(component_type);
    if !component_type_registered {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Warning,
            "missing_component_provider",
            path,
            format!(
                "component type `{component_type}` has no registered provider; node is preserved"
            ),
        ));
    }

    if component_type_registered {
        for (child_index, child) in component.children().iter().enumerate() {
            let Some(child) = child.as_object() else {
                continue;
            };
            let child_type = child.component_type();
            if !registries.accepts_child_type(Some(component_type), child_type) {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Error,
                    "invalid_component_child",
                    format!("{path}.components[{child_index}]"),
                    format!(
                        "component type `{component_type}` does not accept `{child_type}` children"
                    ),
                ));
            }
        }
    }

    check_component_public_urls(component, path, &mut report.diagnostics);
    check_raw_html_content(component, path, &mut report.diagnostics);
    if let Some(raw) = component.extensions.get(crate::FLY_RICH_TEXT_FIELD)
        && let Err(reason) = crate::decode_rich_text_payload(raw)
    {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "rich_text_payload_invalid",
            format!("{path}.{}", crate::FLY_RICH_TEXT_FIELD),
            reason,
        ));
    }
    if let Some(raw) = component.extensions.get(crate::FLY_EMBED_FIELD)
        && let Err(reason) = crate::decode_embed_spec_with_registry(raw, embeds)
    {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "embed_invalid",
            format!("{path}.{}", crate::FLY_EMBED_FIELD),
            reason,
        ));
    }
}

pub fn validate_component_public_urls(document: &ProjectDocument) -> Vec<ValidationDiagnostic> {
    let mut diagnostics = Vec::new();
    document.project().visit_components(|component, _, path| {
        check_component_public_urls(component, path, &mut diagnostics);
    });
    diagnostics
}

/// Report that a `raw_html` component's content is shown as text rather than parsed as markup.
///
/// The type is kept because the codec must round-trip documents authored elsewhere, but the
/// renderer has no raw HTML sink — by design, and none is planned while embeds stay out of the
/// static publish policy (`DANGEROUS_COMPONENT_TYPES` in `rustok-page-builder`). Without this
/// warning the degradation was silent: an author pasted markup into the block, published, and saw
/// the source itself on the page with nothing anywhere saying why (functional audit `G-28`).
///
/// A warning, not an error: the document is still safe to publish, and existing documents that
/// carry the block must not start failing their publish gates because the diagnostic was added.
fn check_raw_html_content(
    component: &ComponentObject,
    path: &str,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) {
    if !component
        .component_type()
        .trim()
        .eq_ignore_ascii_case("raw_html")
    {
        return;
    }
    let has_visible_content = component
        .extensions
        .get("content")
        .and_then(Value::as_str)
        .is_some_and(|content| !content.trim().is_empty());
    if !has_visible_content {
        return;
    }
    diagnostics.push(diagnostic(
        ValidationSeverity::Warning,
        "raw_html_not_rendered",
        format!("{path}.content"),
        "raw_html content is escaped and rendered as text, never as markup; the type exists for \
         lossless round-tripping of documents authored elsewhere",
    ));
}

/// URL-attribute checks for a single component.
///
/// Shared by [`validate_component_public_urls`] — which three other modules call on their own —
/// and by the unified validation walk, so the two cannot drift apart.
fn check_component_public_urls(
    component: &ComponentObject,
    path: &str,
    diagnostics: &mut Vec<ValidationDiagnostic>,
) {
    for (name, value) in &component.attributes {
        let normalized_name = name.to_ascii_lowercase();
        if normalized_name == "srcset" {
            if !value
                .as_str()
                .is_some_and(|value| safe_url::srcset_allowed(value, &UrlPolicy::permissive()))
            {
                diagnostics.push(diagnostic(
                    ValidationSeverity::Error,
                    "runtime_public_url_invalid",
                    format!("{path}.attributes.{name}"),
                    "srcset contains malformed or unsupported image candidates",
                ));
            }
            continue;
        }
        let Some(kind) = UrlAttributeKind::for_attribute(&normalized_name) else {
            continue;
        };
        let Some(value) = value.as_str() else {
            diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "runtime_public_url_invalid",
                format!("{path}.attributes.{name}"),
                format!("URL attribute `{name}` must be a string"),
            ));
            continue;
        };
        if !public_url_allowed(value, kind) {
            diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "runtime_public_url_invalid",
                format!("{path}.attributes.{name}"),
                format!("URL attribute `{name}` contains an unsafe or unsupported URL"),
            ));
        }
    }
}

/// Validation accepts every URL form the renderer could legitimately emit under *some* policy.
///
/// This used to be a byte-for-byte copy of the renderer's logic under `*_public_*` names, so the
/// two could silently diverge. Both now share `safe_url`.
fn public_url_allowed(value: &str, kind: UrlAttributeKind) -> bool {
    safe_url::url_allowed(value, kind, &UrlPolicy::permissive())
}

fn validate_assets(document: &ProjectDocument, report: &mut ValidationReport) {
    let catalog = AssetCatalog::from_document(document);
    report.asset_count = catalog.assets.len() + catalog.unknown_entries.len();
    for duplicate in &catalog.duplicate_ids {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "duplicate_asset_id",
            "assets",
            format!("asset id `{duplicate}` is duplicated"),
        ));
    }
    for asset in &catalog.assets {
        let invalid_reason = if asset.id.trim().is_empty() {
            Some("must not be empty")
        } else if asset.id.len() > 256 {
            Some("must be 256 bytes or fewer")
        } else if asset.id.chars().any(char::is_control) {
            Some("must not contain control characters")
        } else {
            None
        };
        if let Some(reason) = invalid_reason {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "invalid_asset_id",
                "assets",
                format!("asset id {reason}"),
            ));
        }
    }
    if !catalog.unknown_entries.is_empty() {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Info,
            "opaque_asset_entries",
            "assets",
            format!(
                "{} asset entries are opaque and preserved without normalization",
                catalog.unknown_entries.len()
            ),
        ));
    }
    for message in catalog.validate(&AssetPolicy::default()) {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Warning,
            "asset_policy_warning",
            "assets",
            message,
        ));
    }
}

fn validate_style_rules(
    document: &ProjectDocument,
    index: &ComponentIndex,
    report: &mut ValidationReport,
) {
    let catalog = StyleRuleCatalog::from_document(document);
    report.style_rule_count = catalog.rules.len() + catalog.unknown_entries.len();
    let mut identities = BTreeSet::new();
    for (rule_index, rule) in catalog.rules.iter().enumerate() {
        let path = format!("styles[{rule_index}]");
        if let Some(component_id) = rule.component_id.as_deref() {
            // Was `document.contains_component(...)`, i.e. a full walk of every page per rule.
            if !index.contains(component_id) {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Warning,
                    "orphan_component_style_rule",
                    &path,
                    format!(
                        "style rule references missing component `{component_id}` and is preserved"
                    ),
                ));
            }
            let identity = format!("{}|{}", component_id, rule.scope.stable_key());
            if !identities.insert(identity) {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Warning,
                    "duplicate_component_style_rule",
                    &path,
                    format!(
                        "multiple style rules target component `{component_id}` in the same scope"
                    ),
                ));
            }
        }
        if let Some(query) = rule.scope.media_query() {
            if query.trim().is_empty() {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Error,
                    "empty_media_query",
                    &path,
                    "responsive style rule has an empty media query",
                ));
            } else if !safe_media_query(query) {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Warning,
                    "unsupported_media_query",
                    &path,
                    "responsive style rule uses a media query outside the renderer's safe grammar; it is preserved but will not be rendered",
                ));
            }
        }
        if rule.component_id.is_none() && class_rule_selector(&rule.selector_names).is_none() {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Warning,
                "unsupported_style_selector",
                &path,
                "style rule does not use a plain class selector; it is preserved but will not be rendered",
            ));
        }
        match &rule.scope {
            StyleRuleScope::State { pseudo } | StyleRuleScope::MediaState { pseudo, .. }
                if crate::normalize_pseudo_class(pseudo).is_none() =>
            {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Warning,
                    "unsupported_pseudo_class",
                    &path,
                    format!(
                        "style rule targets unsupported pseudo-class `{pseudo}`; it is preserved for round-tripping but will not be rendered"
                    ),
                ));
            }
            _ => {}
        }
        if rule.declarations.is_empty() {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Info,
                "empty_style_rule",
                &path,
                "style rule has no declarations",
            ));
        }
    }
    if !catalog.unknown_entries.is_empty() {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Info,
            "opaque_style_rules",
            "styles",
            format!(
                "{} style rules are opaque and preserved without normalization",
                catalog.unknown_entries.len()
            ),
        ));
    }
}

fn metadata_url_allowed(value: &str, allow_data_image: bool) -> bool {
    value.trim().is_empty() || safe_url::head_url(value, allow_data_image).is_some()
}

fn deduplicate_diagnostics(diagnostics: &mut Vec<ValidationDiagnostic>) {
    let mut seen = BTreeSet::new();
    diagnostics.retain(|diagnostic| {
        seen.insert((
            diagnostic.severity as u8,
            diagnostic.code.clone(),
            diagnostic.path.clone(),
            diagnostic.message.clone(),
        ))
    });
}

fn symbol_materialization_diagnostic(error: &crate::FlyError) -> Option<ValidationDiagnostic> {
    let code = match error {
        crate::FlyError::MaximumNodesExceeded { .. } => "symbol_expansion_maximum_nodes_exceeded",
        crate::FlyError::MaximumStyleRulesExceeded { .. } => {
            "symbol_expansion_maximum_style_rules_exceeded"
        }
        crate::FlyError::MaximumAssetsExceeded { .. } => "symbol_expansion_maximum_assets_exceeded",
        crate::FlyError::InvalidAssetReference(message)
            if message.contains("conflicts with an existing asset") =>
        {
            "symbol_asset_materialization_invalid"
        }
        crate::FlyError::InvalidSymbolReference(message)
            if message.contains("collides with the page") =>
        {
            "symbol_form_id_page_collision"
        }
        // Missing references, cycles, malformed instances and invalid definitions already have
        // more precise diagnostics in validate_symbols.
        _ => return None,
    };
    Some(diagnostic(
        ValidationSeverity::Error,
        code,
        FLY_SYMBOLS_FIELD,
        error.to_string(),
    ))
}

fn diagnostic(
    severity: ValidationSeverity,
    code: impl Into<String>,
    path: impl Into<String>,
    message: impl Into<String>,
) -> ValidationDiagnostic {
    ValidationDiagnostic {
        severity,
        code: code.into(),
        path: path.into(),
        message: message.into(),
    }
}

fn validate_symbols(
    document: &ProjectDocument,
    registries: &RegistrySet,
    embeds: &EmbedProviderRegistry,
    limits: ValidationLimits,
    report: &mut ValidationReport,
) {
    if let Some(block) = document.project().extensions.get(FLY_SYMBOLS_FIELD)
        && let Err(error) =
            crate::codec::ensure_depth_within_limit(block, crate::MAXIMUM_DECODE_DEPTH)
    {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "symbol_catalog_depth_exceeded",
            FLY_SYMBOLS_FIELD,
            format!("symbol catalog exceeds safe JSON depth: {error}"),
        ));
        return;
    }
    if document
        .project()
        .extensions
        .get(FLY_SYMBOLS_FIELD)
        .is_some_and(|block| !block.is_array())
    {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "malformed_symbol_catalog",
            FLY_SYMBOLS_FIELD,
            "flySymbols must be an array",
        ));
    }
    let mut catalog = BTreeMap::new();
    let entries = crate::SymbolDescriptor::entries_from_document(document);
    if entries.len() > crate::MAX_SYMBOL_DEFINITIONS {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "too_many_symbol_definitions",
            FLY_SYMBOLS_FIELD,
            format!(
                "site symbol catalog exceeds {} definitions",
                crate::MAX_SYMBOL_DEFINITIONS
            ),
        ));
    }
    for (path, entry) in entries {
        if crate::symbol::symbol_definition_size_exceeds_limit(&entry) {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "symbol_definition_limit_exceeded",
                &path,
                format!(
                    "symbol definition exceeds {} bytes",
                    crate::MAX_SYMBOL_DEFINITION_BYTES
                ),
            ));
            continue;
        }
        let Some(descriptor) = crate::SymbolDescriptor::from_value(&entry) else {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "malformed_symbol_definition",
                &path,
                "symbol definition must be an object with a non-empty id and components",
            ));
            continue;
        };
        if let Err(error) = crate::symbol::validate_definition(&descriptor) {
            let message = error.to_string();
            let code = if message.contains("exceeds") {
                "symbol_definition_limit_exceeded"
            } else if message.contains("duplicate component id") {
                "duplicate_symbol_component_id"
            } else if message.contains("component id") {
                "invalid_symbol_component_id"
            } else if message.contains("duplicate HTML id") {
                "duplicate_symbol_html_id"
            } else if message.contains("duplicate form id") {
                "duplicate_symbol_form_id"
            } else if message.contains("form id") {
                "symbol_form_dom_id_conflict"
            } else if message.contains("symbol id") {
                "invalid_symbol_id"
            } else {
                "invalid_symbol_definition"
            };
            report
                .diagnostics
                .push(diagnostic(ValidationSeverity::Error, code, &path, message));
        } else {
            // Symbol definitions are authored content too. Validate their component trees with
            // the same URL, raw-HTML, rich-text, embed and provider checks as page components,
            // but keep each definition's node budget independent of the live page tree.
            let mut symbol_report = ValidationReport::default();
            let mut symbol_component_ids = BTreeSet::new();
            let mut symbol_slot_count = 0;
            for (component_index, component) in descriptor.components.iter().enumerate() {
                walk_component(
                    component,
                    1,
                    &format!("{path}.components[{component_index}]"),
                    Some((registries, embeds)),
                    limits,
                    crate::DocumentKind::Page,
                    &mut symbol_component_ids,
                    &mut symbol_slot_count,
                    &mut symbol_report,
                );
            }
            if symbol_report.node_count > limits.maximum_nodes {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Error,
                    "symbol_definition_maximum_nodes_exceeded",
                    &path,
                    format!(
                        "symbol definition contains {} components, exceeding configured maximum {}",
                        symbol_report.node_count, limits.maximum_nodes
                    ),
                ));
            }
            report.diagnostics.extend(symbol_report.diagnostics);
        }
        if catalog.insert(descriptor.id.clone(), descriptor).is_some() {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "duplicate_symbol_id",
                &path,
                "symbol id is defined more than once",
            ));
        }
    }
    for (symbol_id, descriptor) in &catalog {
        for reference in crate::symbol_references(&descriptor.components) {
            if !catalog.contains_key(&reference) {
                report.diagnostics.push(diagnostic(
                    ValidationSeverity::Error,
                    "symbol_reference_missing",
                    format!("{FLY_SYMBOLS_FIELD}({symbol_id})"),
                    format!("symbol definition references missing symbol `{reference}`"),
                ));
            }
        }
    }
    for cycle in crate::symbol_reference_cycles(document) {
        report.diagnostics.push(diagnostic(
            ValidationSeverity::Error,
            "symbol_cycle",
            FLY_SYMBOLS_FIELD,
            format!("symbol definitions form a reference cycle: {cycle}"),
        ));
    }
    for instance in crate::symbol::symbol_instances_in_document(document) {
        let path = instance.path;
        if instance.malformed_symbol_id {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "invalid_symbol_id",
                &path,
                "symbol reference must be a string identifier",
            ));
            continue;
        }
        let Some(symbol_id) = instance.symbol_id.as_deref() else {
            continue;
        };
        if crate::validate_identifier(symbol_id).is_err() {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "invalid_symbol_id",
                &path,
                format!("symbol reference `{symbol_id}` is not a valid identifier"),
            ));
        } else if !catalog.contains_key(symbol_id) {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "symbol_reference_missing",
                &path,
                format!("component references missing symbol `{symbol_id}`"),
            ));
        }
        if instance.component_id.is_none() {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "symbol_instance_without_id",
                &path,
                "symbol instance must carry a component id",
            ));
        }
        if instance.has_children {
            report.diagnostics.push(diagnostic(
                ValidationSeverity::Error,
                "symbol_instance_with_children",
                &path,
                "symbol instance must not carry children at rest; definition content is expanded at resolution",
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GrapesJsCodec, RegistrySet};
    use serde_json::json;

    #[test]
    fn validates_pages_assets_orphan_rules_and_runtime_extensions() {
        let document = GrapesJsCodec::decode_value(json!({
            "assets": [
                { "id": "asset", "src": "/one.png" },
                { "id": "asset", "src": "/two.png" }
            ],
            "styles": [{
                "selectors": [{ "name": "missing", "type": 2 }],
                "style": { "color": "red" },
                "flyComponentId": "missing"
            }],
            "pages": [{
                "id": "home",
                "flyPageMeta": {
                    "slug": "Not Normalized!",
                    "title": "This title is deliberately much longer than seventy characters so validation reports it"
                },
                "component": { "id": "root", "type": "wrapper" }
            }],
            "flyRuntimeContextSchema": [{
                "id": "invalid-root",
                "path": "",
                "kind": "object"
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "duplicate_asset_id")
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "orphan_component_style_rule")
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "non_normalized_page_slug")
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "runtime_context_field_path_invalid")
        );
        assert_eq!(report.page_count, 1);
        assert_eq!(report.asset_count, 2);
        assert_eq!(report.style_rule_count, 1);
    }

    #[test]
    fn rejects_blank_oversized_and_control_character_asset_ids() {
        let document = GrapesJsCodec::decode_value(json!({
            "assets": [
                { "id": "", "src": "/blank.png" },
                { "id": format!("bad{}id", '\u{0001}'), "src": "/control.png" },
                { "id": "x".repeat(257), "src": "/large.png" }
            ],
            "pages": [{
                "id": "home",
                "component": { "id": "root", "type": "wrapper" }
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert_eq!(
            report
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.code == "invalid_asset_id")
                .count(),
            3
        );
    }

    #[test]
    fn project_validation_rejects_symbol_definitions_over_the_raw_byte_limit() {
        let document = GrapesJsCodec::decode_value(json!({
            "flySymbols": [{
                "id": "large-symbol",
                "components": [{ "id": "symbol-root", "type": "wrapper" }],
                "unknownExtension": "x".repeat(crate::MAX_SYMBOL_DEFINITION_BYTES + 1)
            }],
            "pages": [{
                "component": { "id": "page-root", "type": "wrapper" }
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "symbol_definition_limit_exceeded" })
        );
    }

    #[test]
    fn project_validation_enforces_symbol_component_limits() {
        let children = (0..crate::MAX_SYMBOL_COMPONENTS)
            .map(|index| json!({ "id": format!("symbol-child-{index}"), "type": "text" }))
            .collect::<Vec<_>>();
        let document = GrapesJsCodec::decode_value(json!({
            "flySymbols": [{
                "id": "large-symbol",
                "components": [{
                    "id": "symbol-root",
                    "type": "wrapper",
                    "components": children
                }]
            }],
            "pages": [{
                "component": { "id": "page-root", "type": "wrapper" }
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "symbol_definition_limit_exceeded" })
        );
    }

    #[test]
    fn page_content_slot_rejects_opaque_children() {
        let document = GrapesJsCodec::decode_value(json!({
            "flyDocumentKind": "layout_template",
            "pages": [{
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "slot",
                        "type": "page_content_slot",
                        "components": { "id": "opaque-child" }
                    }]
                }
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "page_content_slot_cannot_have_children" })
        );
    }

    #[test]
    fn validates_symbol_references_inside_object_valued_opaque_children() {
        let document = GrapesJsCodec::decode_value(json!({
            "flySymbols": [{
                "id": "cta",
                "components": [{ "id": "cta-1", "type": "text" }]
            }],
            "pages": [{
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": {
                        "id": "opaque-parent",
                        "type": "custom-wrapper",
                        "components": {
                            "id": "nested-slot",
                            "type": "symbol",
                            "symbolId": "missing",
                            "components": { "id": "opaque-child" }
                        }
                    }
                }
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        // Opaque object-valued child paths are structural paths, not component-id labels.
        assert!(report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "symbol_reference_missing"
                && diagnostic.path.starts_with("pages[0].component.components")
                && diagnostic.message.contains("missing symbol")
        }));
        assert!(report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "symbol_instance_with_children"
                && diagnostic.path.starts_with("pages[0].component.components")
        }));
    }

    #[test]
    fn symbol_instance_rejects_opaque_children() {
        let document = GrapesJsCodec::decode_value(json!({
            "flySymbols": [{
                "id": "cta",
                "components": [{ "id": "cta-1", "type": "text" }]
            }],
            "pages": [{
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "slot",
                        "type": "symbol",
                        "symbolId": "cta",
                        "components": { "id": "opaque-child" }
                    }]
                }
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "symbol_instance_with_children" })
        );
    }

    #[test]
    fn validates_nested_object_opaque_children_for_identity_and_depth() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": {
                        "id": "opaque-parent",
                        "components": {
                            "id": "opaque-parent"
                        }
                    }
                }
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits {
                maximum_depth: 1,
                ..ValidationLimits::default()
            },
        );

        assert_eq!(report.node_count, 3);
        assert_eq!(report.maximum_depth, 2);
        assert!(report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "maximum_depth_exceeded"
                && diagnostic.path.ends_with("components.components")
        }));
        assert!(report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "duplicate_component_id"
                && diagnostic.path.ends_with("components.components")
        }));
    }

    #[test]
    fn warns_when_style_rules_cannot_be_rendered() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{ "id": "hero", "type": "text", "content": "Hello" }]
                }
            }],
            "styles": [
                {
                    "selectors": ["div > .hero"],
                    "style": { "color": "red" }
                },
                {
                    "selectors": [{ "name": "hero", "type": 2 }],
                    "atRuleType": "media",
                    "mediaText": "(max-width: 600px) } body { color: red",
                    "style": { "color": "blue" }
                }
            ]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert!(report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "unsupported_style_selector"
                && diagnostic.severity == ValidationSeverity::Warning
        }));
        assert!(report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "unsupported_media_query"
                && diagnostic.severity == ValidationSeverity::Warning
        }));
    }

    #[test]
    fn empty_project_is_invalid() {
        let document = GrapesJsCodec::decode_value(json!({ "pages": [] })).expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert!(!report.is_valid());
        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "missing_pages")
        );
    }

    #[test]
    fn validates_registered_parent_child_contracts() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "list",
                        "type": "list",
                        "components": [{ "id": "bad-child", "type": "text" }]
                    }]
                }
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert!(report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "invalid_component_child"
                && diagnostic.path.ends_with("components[0]")
        }));
    }

    #[test]
    fn unsafe_metadata_urls_are_reported() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "flyPageMeta": {
                    "canonical_url": "//attacker.example/path",
                    "open_graph_image": "data:image/svg+xml,<svg/>"
                },
                "component": { "id": "root", "type": "wrapper" }
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert_eq!(
            report
                .diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.code == "invalid_page_metadata_url")
                .count(),
            2
        );
    }

    #[test]
    fn metadata_and_srcset_diagnostics_match_render_admission() {
        let long_url = format!("/{}", "a".repeat(crate::safe_url::MAXIMUM_URL_LENGTH));
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "flyPageMeta": {
                    "canonical_url": long_url,
                    "twitter_image": "https://example.test:99999/image"
                },
                "component": {"id": "root", "type": "wrapper", "components": [{
                    "id": "image", "type": "image",
                    "attributes": {"srcset": "/a.webp 1x, /b.webp 1.0x"}
                }]}
            }]
        }))
        .expect("document");
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        for field in ["canonical_url", "twitter_image"] {
            assert!(
                report.diagnostics.iter().any(|diagnostic| {
                    diagnostic.code == "invalid_page_metadata_url"
                        && diagnostic.path.ends_with(field)
                }),
                "missing {field}"
            );
        }
        assert!(report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "runtime_public_url_invalid" && diagnostic.path.ends_with(".srcset")
        }));
        assert!(
            validate_component_public_urls(&document)
                .iter()
                .any(|diagnostic| { diagnostic.path.ends_with(".srcset") })
        );
    }

    #[test]
    fn symbol_definition_components_receive_the_page_static_url_policy() {
        let document = GrapesJsCodec::decode_value(json!({
            "flySymbols": [{
                "id": "cta",
                "components": [{
                    "id": "unsafe-link",
                    "type": "link",
                    "attributes": { "href": "javascript:alert(1)" }
                }]
            }],
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "cta-instance",
                        "type": "symbol",
                        "symbolId": "cta"
                    }]
                }
            }]
        }))
        .expect("document");

        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert!(
            report.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == "runtime_public_url_invalid"
                    && diagnostic.path.contains("flySymbols")
            }),
            "{:?}",
            report.diagnostics
        );
    }

    #[test]
    fn symbol_definitions_respect_custom_component_limits() {
        let document = GrapesJsCodec::decode_value(json!({
            "flySymbols": [{
                "id": "cta",
                "components": [{
                    "id": "first",
                    "type": "text"
                }, {
                    "id": "second",
                    "type": "text"
                }]
            }],
            "pages": [{
                "id": "home",
                "component": { "id": "root", "type": "wrapper" }
            }]
        }))
        .expect("document");
        let limits = ValidationLimits {
            maximum_nodes: 1,
            ..ValidationLimits::default()
        };

        let report = validate_project(&document, &RegistrySet::with_builtins(), limits);

        assert!(report.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == "symbol_definition_maximum_nodes_exceeded"
                && diagnostic.severity == ValidationSeverity::Error
        }));
    }

    #[test]
    fn symbol_expansion_budget_is_reported_by_project_validation() {
        let symbol_components = (0..crate::MAX_SYMBOL_COMPONENTS)
            .map(|index| {
                json!({
                    "id": format!("node-{index}"),
                    "type": "text"
                })
            })
            .collect::<Vec<_>>();
        let instances = (0..20)
            .map(|index| {
                json!({
                    "id": format!("instance-{index}"),
                    "type": "symbol",
                    "symbolId": "heavy"
                })
            })
            .collect::<Vec<_>>();
        let document = GrapesJsCodec::decode_value(json!({
            "flySymbols": [{
                "id": "heavy",
                "components": symbol_components
            }],
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": instances
                }
            }]
        }))
        .expect("document");

        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "symbol_expansion_maximum_nodes_exceeded" }),
            "{:?}",
            report.diagnostics
        );
    }

    #[test]
    fn public_url_attributes_are_revalidated_for_rendering() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": "bad-link",
                        "type": "link",
                        "attributes": { "href": "javascript:alert(1)" }
                    }, {
                        "id": "bad-image",
                        "type": "image",
                        "attributes": { "src": "data:image/svg+xml,<svg/>" }
                    }, {
                        "id": "bad-form",
                        "type": "form",
                        "attributes": { "action": "//evil.example/submit" }
                    }]
                }
            }]
        }))
        .expect("document");
        let diagnostics = validate_component_public_urls(&document);
        assert_eq!(
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.severity == ValidationSeverity::Error)
                .count(),
            3
        );
    }

    #[test]
    fn identifier_rule_allows_grapesjs_shapes_and_rejects_injection_payloads() {
        for id in [
            "hero",
            "i3kj",
            "hero--rep-0",
            "fly-section-12",
            "ns:block.v2",
            "a_b",
        ] {
            assert!(validate_identifier(id).is_ok(), "rejected `{id}`");
        }
        for id in [
            "",
            "x\"]{}</style><script>alert(1)</script>",
            "has space",
            "quote\"inside",
            "angle<bracket",
            "emoji\u{1f600}",
            &"x".repeat(MAXIMUM_IDENTIFIER_LENGTH + 1),
        ] {
            assert!(validate_identifier(id).is_err(), "accepted `{id}`");
        }
    }

    #[test]
    fn hostile_component_and_page_ids_are_validation_errors() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home</style>",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{ "id": "hero\"><script>", "type": "section" }]
                }
            }]
        }))
        .expect("decode");

        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        let codes = report
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<Vec<_>>();

        assert!(codes.contains(&"invalid_page_id"), "{codes:?}");
        assert!(codes.contains(&"invalid_component_id"), "{codes:?}");
    }

    #[test]
    fn opaque_components_with_non_string_ids_are_validation_errors() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": 42,
                        "type": "future-widget"
                    }]
                }
            }]
        }))
        .expect("decode");

        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert!(
            report.diagnostics.iter().any(|diagnostic| {
                diagnostic.code == "invalid_component_id"
                    && diagnostic.path.ends_with("components[0].id")
                    && diagnostic.severity == ValidationSeverity::Error
            }),
            "{:?}",
            report.diagnostics
        );
    }

    #[test]
    fn the_editor_heals_invalid_ids_instead_of_deadlocking_on_them() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{ "id": "hero</style><script>", "type": "section" }]
                }
            }]
        }))
        .expect("decode");

        // `FlyEditor::new` runs `ensure_stable_ids`, which must replace the hostile id; otherwise
        // validation would reject every subsequent command and the document could never be fixed.
        let mut editor = crate::FlyEditor::new(document, RegistrySet::with_builtins());
        let report = editor.validate();

        assert!(
            !report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "invalid_component_id"),
            "{:?}",
            report.diagnostics
        );

        // The document stays editable, which is the property that matters: validation errors abort
        // `apply`, so an unhealed id would make every further command fail.
        editor
            .apply(crate::EditorCommand::Patch {
                component_id: "root".to_string(),
                patch: crate::ComponentPatch::default(),
            })
            .expect("document remains editable");
    }

    #[test]
    fn opaque_components_are_reported_and_still_counted() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [
                        { "id": "ok", "type": "section" },
                        ["this is not a component object"]
                    ]
                }
            }]
        }))
        .expect("decode");

        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert_eq!(report.opaque_component_count, 1);
        let opaque = report
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == "opaque_component")
            .expect("opaque diagnostic");
        assert_eq!(opaque.path, "pages[0].component.components[1]");

        // root + ok + the opaque node. It used to be 2: the opaque node was invisible.
        assert_eq!(report.node_count, 3);
    }

    #[test]
    fn opaque_subtrees_cannot_be_used_to_evade_the_node_budget() {
        // The bypass: wrap a large subtree in a shape the typed model rejects and it stopped
        // counting toward `maximum_nodes` entirely.
        let mut nested = json!({ "id": "deep-leaf", "components": [] });
        for index in 0..40 {
            nested = json!({
                "id": format!("deep-{index}"),
                "components": [nested],
                "providerOnly": true
            });
        }
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    // A numeric `id` cannot deserialize into `Option<String>`, so the whole
                    // object falls through the untagged enum into `Opaque`.
                    "components": [{ "id": 0, "components": [nested] }]
                }
            }]
        }))
        .expect("decode");

        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits {
                maximum_nodes: 10,
                maximum_depth: 64,
            },
        );

        assert!(
            report.node_count > 40,
            "opaque subtree was not counted: {}",
            report.node_count
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "maximum_nodes_exceeded"),
            "node budget was evaded via an opaque subtree"
        );
    }

    #[test]
    fn hostile_ids_inside_opaque_subtrees_are_still_rejected() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{
                        "id": 0,
                        "components": [{ "id": "evil</style><script>" }]
                    }]
                }
            }]
        }))
        .expect("decode");

        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "invalid_component_id"),
            "{:?}",
            report.diagnostics
        );
    }

    #[test]
    fn duplicate_ids_are_detected_across_typed_and_opaque_components() {
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [
                        { "id": "hero", "type": "section" },
                        { "id": 0, "components": [{ "id": "hero" }] }
                    ]
                }
            }]
        }))
        .expect("decode");

        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "duplicate_component_id"),
            "{:?}",
            report.diagnostics
        );
    }

    #[test]
    fn the_unified_walk_still_reports_every_class_of_finding() {
        // Typed checks, URL-attribute checks and opaque checks used to be three separate
        // traversals. Folding them into one is only safe if nothing is dropped on the way, so
        // this document triggers one finding of each class at once.
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [
                        { "id": "bad id!", "type": "section" },
                        {
                            "id": "link",
                            "type": "link",
                            "attributes": { "href": "javascript:alert(1)" }
                        },
                        { "id": 0, "components": [{ "id": "inside-opaque" }] }
                    ]
                }
            }]
        }))
        .expect("decode");

        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );

        let codes = report
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<BTreeSet<_>>();

        for expected in [
            "invalid_component_id",
            "runtime_public_url_invalid",
            "opaque_component",
        ] {
            assert!(codes.contains(expected), "missing {expected}: {codes:?}");
        }

        // root + bad id + link + opaque node + the node nested inside it.
        assert_eq!(report.node_count, 5);
        assert_eq!(report.opaque_component_count, 1);
    }

    #[test]
    fn the_standalone_url_pass_agrees_with_the_unified_walk() {
        // Three other modules call `validate_component_public_urls` directly, so the shared
        // helper must produce identical findings in both paths.
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [
                        { "id": "a", "type": "link", "attributes": { "href": "javascript:x" } },
                        { "id": "b", "type": "image", "attributes": { "src": "/ok.png" } },
                        { "id": "c", "type": "link", "attributes": { "href": { "nested": 1 } } }
                    ]
                }
            }]
        }))
        .expect("decode");

        let standalone = validate_component_public_urls(&document)
            .into_iter()
            .map(|diagnostic| (diagnostic.code, diagnostic.path))
            .collect::<BTreeSet<_>>();

        let unified = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        )
        .diagnostics
        .into_iter()
        .filter(|diagnostic| diagnostic.code == "runtime_public_url_invalid")
        .map(|diagnostic| (diagnostic.code, diagnostic.path))
        .collect::<BTreeSet<_>>();

        assert!(!standalone.is_empty(), "test document triggered nothing");
        assert_eq!(standalone, unified);
    }

    #[test]
    fn test_validate_patch_incremental() {
        let document = crate::GrapesJsCodec::decode_value(serde_json::json!({
            "pages": [{
                "id": "page-1",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [
                        { "id": "btn", "type": "button", "content": "Click" }
                    ]
                }
            }]
        }))
        .expect("decode");

        let registries = RegistrySet::with_builtins();
        let full_report = validate_project(&document, &registries, ValidationLimits::default());
        let incremental = validate_patch_incremental(
            &document,
            "btn",
            &full_report,
            &registries,
            ValidationLimits::default(),
        );
        assert!(incremental.is_some());
    }

    #[test]
    fn page_content_slot_in_standard_page_is_forbidden() {
        let mut document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "page-1",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [
                        { "id": "slot", "type": "page_content_slot" }
                    ]
                }
            }]
        }))
        .expect("decode");

        document.set_document_kind(crate::DocumentKind::Page);
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == "forbidden_page_content_slot")
        );
    }

    #[test]
    fn source_structure_checks_opaque_slots_without_resolving_linked_sections() {
        let mut source = json!({
            "flyDocumentKind": "starter_preset",
            "pages": [{
                "id": "p",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{ "id": "linked", "type": "symbol", "symbolId": "unbound" }]
                }
            }]
        });
        let thin = GrapesJsCodec::decode_ref(&source).expect("thin blueprint");
        assert!(
            validate_source_structure(&thin, ValidationLimits::default())
                .errors()
                .next()
                .is_none()
        );

        source["pages"][0]["component"]["components"][0]["components"] =
            json!({ "id": "slot", "type": "page_content_slot" });
        let with_slot = GrapesJsCodec::decode_ref(&source).expect("blueprint with opaque children");
        let report = validate_source_structure(&with_slot, ValidationLimits::default());
        let error = report.errors().next().expect("layout-only slot");
        assert_eq!(error.code, "forbidden_page_content_slot");
        assert_eq!(error.path, "pages[0].component.components[0].components");
    }

    #[test]
    fn layout_template_slot_invariants() {
        // Missing slot
        let mut doc_missing = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "layout-1",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [{ "id": "header", "type": "section" }]
                }
            }]
        }))
        .expect("decode");
        doc_missing.set_document_kind(crate::DocumentKind::LayoutTemplate);
        let report = validate_project(
            &doc_missing,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == "layout_template_missing_content_slot")
        );

        // Multiple slots
        let mut doc_multiple = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "layout-1",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [
                        { "id": "slot1", "type": "page_content_slot" },
                        { "id": "slot2", "type": "page_content_slot" }
                    ]
                }
            }]
        }))
        .expect("decode");
        doc_multiple.set_document_kind(crate::DocumentKind::LayoutTemplate);
        let report = validate_project(
            &doc_multiple,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == "layout_template_multiple_content_slots")
        );

        // Valid layout with exactly one slot
        let mut doc_valid = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "layout-1",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [
                        { "id": "header", "type": "section" },
                        { "id": "main-slot", "type": "page_content_slot" },
                        { "id": "footer", "type": "section" }
                    ]
                }
            }]
        }))
        .expect("decode");
        doc_valid.set_document_kind(crate::DocumentKind::LayoutTemplate);
        let report = validate_project(
            &doc_valid,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert!(
            !report
                .diagnostics
                .iter()
                .any(|d| d.code.contains("content_slot"))
        );

        // Slot with forbidden children
        let mut doc_children = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "layout-1",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [
                        {
                            "id": "main-slot",
                            "type": "page_content_slot",
                            "components": [{ "id": "nested", "type": "text", "content": "not allowed" }]
                        }
                    ]
                }
            }]
        }))
        .expect("decode");
        doc_children.set_document_kind(crate::DocumentKind::LayoutTemplate);
        let report = validate_project(
            &doc_children,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| d.code == "page_content_slot_cannot_have_children")
        );
    }

    #[test]
    fn opaque_component_at_the_depth_limit_is_not_counted_one_level_too_deep() {
        let limits = ValidationLimits::default();
        let mut component = json!({ "type": 42 });
        for index in 0..limits.maximum_depth {
            component = json!({
                "id": format!("wrapper-{index}"),
                "type": "wrapper",
                "components": [component]
            });
        }
        let project: crate::GrapesProject = serde_json::from_value(json!({
            "pages": [{ "id": "home", "component": component }]
        }))
        .expect("typed project");
        let document = crate::ProjectDocument::new(project);
        let report = validate_project(&document, &RegistrySet::with_builtins(), limits);
        assert_eq!(report.maximum_depth, limits.maximum_depth);
        assert!(
            !report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "maximum_depth_exceeded"),
            "opaque children must use their actual component depth"
        );
    }

    #[test]
    fn fly_editor_uses_the_same_custom_embed_registry_for_validation() {
        let mut embed_node = json!({ "id": "player", "type": "wrapper" });
        embed_node
            .as_object_mut()
            .expect("component object")
            .insert(
                crate::FLY_EMBED_FIELD.to_string(),
                json!({
                    "provider": "custom",
                    "url": "https://player.example.test/frame/123",
                    "title": "Player"
                }),
            );
        let document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [embed_node]
                }
            }]
        }))
        .expect("document");
        let registries = RegistrySet::with_builtins();
        let default_report = validate_project(&document, &registries, ValidationLimits::default());
        assert!(
            default_report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "embed_invalid")
        );

        let mut embeds = crate::EmbedProviderRegistry::with_builtins();
        embeds.register(crate::EmbedProvider {
            id: "custom",
            label: "Custom",
            hosts: &["player.example.test"],
            path_prefixes: &["/frame/"],
        });
        let editor = crate::FlyEditor::new(document, registries).with_embed_registry(embeds);
        let custom_report = editor.validate();
        assert!(
            !custom_report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "embed_invalid")
        );
    }

    #[test]
    fn validation_reports_deep_symbol_catalogs_without_cloning_them() {
        let mut nested = serde_json::Value::Null;
        for _ in 0..=crate::MAXIMUM_DECODE_DEPTH {
            nested = serde_json::Value::Array(vec![nested]);
        }
        let mut project = crate::GrapesProject::default();
        project
            .extensions
            .insert(crate::FLY_SYMBOLS_FIELD.to_string(), nested);
        let document = crate::ProjectDocument::new(project);
        let report = validate_project(
            &document,
            &RegistrySet::with_builtins(),
            ValidationLimits::default(),
        );
        assert!(
            report
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "symbol_catalog_depth_exceeded" })
        );
    }

    #[test]
    fn validation_rejects_excessive_page_asset_and_style_collections_before_walks() {
        let registries = RegistrySet::with_builtins();
        let page_items = (0..=DEFAULT_MAXIMUM_PAGES)
            .map(|index| json!({ "id": format!("page-{index}") }))
            .collect::<Vec<_>>();
        let pages =
            GrapesJsCodec::decode_value(json!({ "pages": page_items })).expect("pages document");
        let pages_report = validate_project(&pages, &registries, ValidationLimits::default());
        assert!(
            pages_report
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "maximum_pages_exceeded" })
        );
        assert_eq!(pages_report.page_count, DEFAULT_MAXIMUM_PAGES + 1);

        let assets = (0..=DEFAULT_MAXIMUM_ASSETS)
            .map(|index| json!({ "id": format!("asset-{index}") }))
            .collect::<Vec<_>>();
        let assets_document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": { "id": "root", "type": "wrapper" }
            }],
            "assets": assets
        }))
        .expect("assets document");
        let assets_report =
            validate_project(&assets_document, &registries, ValidationLimits::default());
        assert!(
            assets_report
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "maximum_assets_exceeded" })
        );
        assert_eq!(assets_report.asset_count, DEFAULT_MAXIMUM_ASSETS + 1);

        let styles = (0..=DEFAULT_MAXIMUM_STYLE_RULES)
            .map(|index| json!({ "selectors": [format!(".rule-{index}")], "style": {} }))
            .collect::<Vec<_>>();
        let styles_document = GrapesJsCodec::decode_value(json!({
            "pages": [{
                "id": "home",
                "component": { "id": "root", "type": "wrapper" }
            }],
            "styles": styles
        }))
        .expect("styles document");
        let styles_report =
            validate_project(&styles_document, &registries, ValidationLimits::default());
        assert!(
            styles_report
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "maximum_style_rules_exceeded" })
        );
        assert_eq!(
            styles_report.style_rule_count,
            DEFAULT_MAXIMUM_STYLE_RULES + 1
        );
    }
}
