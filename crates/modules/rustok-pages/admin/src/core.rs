use crate::model::{CreatePageDraft, PageDetail};
use rustok_page_builder_ports::document::PAGE_BUILDER_DOCUMENT_FORMAT;
use rustok_ui_core::{AdminQueryKey, normalize_ui_text, parse_ui_csv};
use serde_json::{Value, json};

/// Convert a recovery form's one-based page number into the exact index
/// used by Fly. Before the first preview, the page count is not yet known.
pub(crate) fn starter_recovery_preview_index(number: &str, page_count: Option<u32>) -> Option<u32> {
    let count = page_count.unwrap_or(fly::DEFAULT_MAXIMUM_PAGES as u32);
    let index = number.trim().parse::<u32>().ok()?.checked_sub(1)?;
    (index < count).then_some(index)
}

/// Fit a static starter preview to the admin frame's inherited style policy.
pub(crate) fn starter_preview_for_console(html: String, nonce: Option<&str>) -> Option<String> {
    match nonce {
        Some(nonce) => fly::document_html_with_style_nonce(&html, nonce),
        None => fly::document_html_stylesheet(&html)
            .is_some()
            .then_some(html),
    }
}

pub(crate) fn starter_body_is_dirty(
    draft: Option<&fly::ProjectDocument>,
    saved: Option<&fly::ProjectDocument>,
) -> bool {
    draft.is_some() && draft != saved
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn starter_json_filename(key: &str, draft: bool) -> String {
    // Use a single portable filename segment. Catalog keys can contain ':',
    // which is valid in URLs but not in filenames on all operating systems.
    let key: String = key
        .chars()
        .take(128)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let key = key.trim_matches(['.', '-']);
    let key = if key.is_empty() { "template" } else { key };
    let source = if draft { "draft" } else { "saved" };
    format!("starter-{key}-{source}.json")
}

// Bound the browser's local read to the recovery API's published 1 MiB limit.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) const STARTER_RECOVERY_FILE_BYTES: usize = 1024 * 1024;

#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StarterRecoveryFileError {
    TooLarge,
    NotUtf8,
    NotJsonObject,
    #[cfg(target_arch = "wasm32")]
    ReadFailed,
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn starter_recovery_file_json(
    bytes: Vec<u8>,
) -> Result<String, StarterRecoveryFileError> {
    use StarterRecoveryFileError::*;
    if bytes.len() > STARTER_RECOVERY_FILE_BYTES {
        return Err(TooLarge);
    }

    let mut text = String::from_utf8(bytes).map_err(|_| NotUtf8)?;
    if text.starts_with('\u{feff}') {
        text.drain(..'\u{feff}'.len_utf8());
    }
    // Preserve the supplied text. This preflight only recognizes a JSON object;
    // Pages still validates the imported Fly blueprint and section references.
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(_)) => Ok(text),
        Ok(_) | Err(_) => Err(NotJsonObject),
    }
}

/// Export a compact starter body, not the shared catalog projected into the editor.
pub(crate) fn starter_blueprint_json(document: &fly::ProjectDocument) -> fly::FlyResult<String> {
    let mut body = document.clone();
    fly::set_symbol_descriptors(&mut body, Vec::new());
    body.project_mut().extensions.remove("flySymbolsRevision");
    String::from_utf8(fly::GrapesJsCodec::encode_vec(&body)?)
        .map_err(|error| fly::FlyError::Encode(error.to_string()))
}

/// Draft sessions belong to a page. A page change must clear the previous
/// page's route token in the same query update without deleting its session.
/// Pages document locale, separate from the host UI language and from Fly runtime locale.
pub const DOCUMENT_LOCALE_QUERY_KEY: &str = "pages_document_locale";

pub const FLY_DRAFT_QUERY_KEY: &str = "fly_draft";
pub(crate) const BLOG_ARTICLE_TITLE_QUERY_KEY: &str = "pages_blog_article_title";

pub fn page_selection_query_update(page_id: Option<String>) -> Vec<(String, Option<String>)> {
    page_document_selection_query_update(page_id, None)
}

pub(crate) fn page_document_selection_query_update(
    page_id: Option<String>,
    locale: Option<String>,
) -> Vec<(String, Option<String>)> {
    let locale = page_id.as_ref().and(locale);
    vec![
        (AdminQueryKey::PageId.as_str().to_string(), page_id),
        (DOCUMENT_LOCALE_QUERY_KEY.to_string(), locale),
        (FLY_DRAFT_QUERY_KEY.to_string(), None),
        (BLOG_ARTICLE_TITLE_QUERY_KEY.to_string(), None),
    ]
}

/// Points to the saved-document preview, never an editor session or a fallback locale.
#[cfg(feature = "ssr")]
pub(crate) fn saved_translation_preview_href(page_id: &str, locale: &str) -> Option<String> {
    let page_id = uuid::Uuid::parse_str(page_id)
        .ok()
        .filter(|id| !id.is_nil())?;
    let locale = rustok_ui_i18n::normalize_locale_tag(locale)?;
    let key = AdminQueryKey::Locale.as_str();
    let query = rustok_ui_core::encode_ui_query_pairs(&[(key, &locale)]);
    Some(format!("/api/admin/pages/{page_id}/preview?{query}"))
}

pub(crate) fn document_locale(page: &PageDetail) -> Option<&str> {
    page.translation
        .as_ref()
        .map(|translation| translation.locale.as_str())
}

pub(crate) const LIST_PAGE_QUERY_KEY: &str = "pages_list_page";
pub(crate) const UNPUBLISHED_EDITS_QUERY_KEY: &str = "pages_unpublished_edits";
pub(crate) const LIST_PAGE_SIZE: u32 = 20;

pub(crate) fn list_page_number(value: Option<&str>) -> u32 {
    value
        .and_then(|page| page.parse::<u32>().ok())
        .unwrap_or(1)
        .max(1)
}

pub(crate) fn page_list_href(page: u32, unpublished_only: bool, selected: Option<&str>) -> String {
    let page = page.to_string();
    let mut pairs = Vec::with_capacity(3);
    if let Some(selected) = selected {
        pairs.push((AdminQueryKey::PageId.as_str(), selected));
    }
    if page != "1" {
        pairs.push((LIST_PAGE_QUERY_KEY, page.as_str()));
    }
    if unpublished_only {
        pairs.push((UNPUBLISHED_EDITS_QUERY_KEY, "true"));
    }
    format!("?{}", rustok_ui_core::encode_ui_query_pairs(&pairs))
}

pub const LAYOUT_DRAFT_PREVIEW_PATH: &str = "/api/admin/pages/layout/preview";

pub(crate) fn layout_draft_preview_href(locale: &str, slots: &LayoutSlots) -> String {
    let header = slots.header.join(",");
    let footer = slots.footer.join(",");
    let query = rustok_ui_core::encode_ui_query_pairs(&[
        ("locale", locale),
        ("header", &header),
        ("footer", &footer),
    ]);
    // RFC 3986 permits commas and colons in query values. These are solely slot
    // separators and legal identifier characters, and unescaping them keeps the
    // largest valid composition below the standalone host's request-line bound.
    let query = query.replace("%2C", ",").replace("%3A", ":");
    format!("{LAYOUT_DRAFT_PREVIEW_PATH}?{query}")
}

pub const PAGE_LAYOUT_ASSIGNMENT_PATH: &str = "/api/admin/pages/{page_id}/layout-assignment";

pub(crate) fn page_layout_assignment_href(page_id: &str, ui_locale: Option<&str>) -> String {
    let path = PAGE_LAYOUT_ASSIGNMENT_PATH.replace("{page_id}", page_id);
    match ui_locale {
        Some(locale) => format!(
            "{path}?{}",
            rustok_ui_core::encode_ui_query_pairs(&[("ui_locale", locale)])
        ),
        None => path,
    }
}

pub(crate) const LAYOUT_USAGE_KEY: &str = "pages_layout_usage_key";
pub(crate) const LAYOUT_USAGE_LOCALE: &str = "pages_layout_usage_locale";
pub(crate) const LAYOUT_USAGE_AFTER: &str = "pages_layout_usage_after";

pub(crate) fn layout_usage_href(key: &str, locale: &str, after: Option<&str>) -> String {
    let mut pairs = vec![(LAYOUT_USAGE_KEY, key), (LAYOUT_USAGE_LOCALE, locale)];
    if let Some(after) = after {
        pairs.push((LAYOUT_USAGE_AFTER, after));
    }
    format!("?{}", rustok_ui_core::encode_ui_query_pairs(&pairs))
}

pub(crate) const LAYOUT_BLOCKERS_KEY: &str = "pages_layout_blockers_key";
pub(crate) const LAYOUT_BLOCKERS_LOCALE: &str = "pages_layout_blockers_locale";
pub(crate) const LAYOUT_BLOCKERS_AFTER: &str = "pages_layout_blockers_after";
pub(crate) const LAYOUT_BLOCKERS_ANCHOR: &str = "layout-deletion-blockers";

pub(crate) fn layout_blockers_href(key: &str, locale: &str, after: Option<&str>) -> String {
    let path = rustok_ui_core::UiRouteContext::default().admin_module_route_base("pages");
    let mut pairs = vec![(LAYOUT_BLOCKERS_KEY, key), (LAYOUT_BLOCKERS_LOCALE, locale)];
    if let Some(after) = after {
        pairs.push((LAYOUT_BLOCKERS_AFTER, after));
    }
    let query = rustok_ui_core::encode_ui_query_pairs(&pairs);
    format!("{path}?{query}#{LAYOUT_BLOCKERS_ANCHOR}")
}

pub(crate) fn page_workspace_href(page_id: &str, locale: Option<&str>) -> String {
    let path = rustok_ui_core::UiRouteContext::default().admin_module_route_base("pages");
    match locale {
        Some(locale) => format!("{path}{}", page_document_href(page_id, locale)),
        None => {
            let query =
                rustok_ui_core::encode_ui_query_pairs(&[(AdminQueryKey::PageId.as_str(), page_id)]);
            format!("{path}?{query}")
        }
    }
}

pub(crate) fn page_document_href(page_id: &str, locale: &str) -> String {
    let query = rustok_ui_core::encode_ui_query_pairs(&[
        (AdminQueryKey::PageId.as_str(), page_id),
        (DOCUMENT_LOCALE_QUERY_KEY, locale),
    ]);
    format!("?{query}")
}

pub fn slugify(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

pub fn parse_channel_slugs(value: &str) -> Vec<String> {
    let mut items = parse_ui_csv(value)
        .into_iter()
        .map(|item| item.to_ascii_lowercase())
        .collect::<Vec<_>>();
    items.sort();
    items.dedup();
    items
}

pub fn optional_ui_text(value: &str) -> Option<String> {
    normalize_ui_text(value)
}

pub fn ui_text_or_default(value: &str) -> String {
    normalize_ui_text(value).unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageRequiredField {
    Title,
    Slug,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageDraftFormInput<'a> {
    pub locale: &'a str,
    pub title: &'a str,
    pub slug: &'a str,
    pub channel_slugs: &'a str,
    pub template: Option<&'a str>,
}

pub fn build_create_page_draft(
    input: PageDraftFormInput<'_>,
    project_data: Value,
) -> CreatePageDraft {
    CreatePageDraft {
        locale: ui_text_or_default(input.locale),
        title: ui_text_or_default(input.title),
        slug: ui_text_or_default(input.slug),
        document: project_data,
        template: input
            .template
            .and_then(optional_ui_text)
            .or_else(|| Some("default".to_string())),
        channel_slugs: parse_channel_slugs(input.channel_slugs),
    }
}

/// A layout choice is valid only when it exists in the exact-locale key snapshot.
pub fn selected_layout_available(keys: &[String], selected: &str) -> bool {
    keys.iter().any(|key| key == selected)
}

/// An offered action changes only the explicit layout selection. It never
/// substitutes an unavailable key or reselects an already active layout.
pub(crate) fn suggested_layout_choice<'a>(
    keys: &[String],
    suggested: &'a str,
    selected: &str,
) -> Option<&'a str> {
    (suggested != selected && selected_layout_available(keys, suggested)).then_some(suggested)
}

/// Resolve the selected key only from the loaded tenant catalog. A missing key
/// is an error in the UI, never an implicit switch to another starter.
pub fn selected_page_starter(
    starters: &[crate::model::PageStarterSummary],
    key: &str,
) -> Option<crate::model::PageStarterSummary> {
    starters.iter().find(|starter| starter.key == key).cloned()
}

pub fn missing_required_page_field(title: &str, slug: &str) -> Option<PageRequiredField> {
    if title.trim().is_empty() {
        Some(PageRequiredField::Title)
    } else if slug.trim().is_empty() {
        Some(PageRequiredField::Slug)
    } else {
        None
    }
}

pub fn status_badge_class(status: &str) -> &'static str {
    rustok_ui_core::badges::status_badge_class(status)
}

#[derive(Debug, Clone)]
pub struct EditFormSeed {
    pub title: String,
    pub project_data_text: String,
}

/// Message for a page whose authoring document is withheld from the signed-in principal.
pub const DOCUMENT_UNAVAILABLE_MESSAGE: &str = "The document of this page is not available to you: reading it requires the right to save or publish this page";

/// Seed of the editor for a page whose document the principal may read
/// (`PageDetail::document_readable`). A page without a document gets the starter document;
/// callers must not ask for a seed when the document is withheld, because the starter
/// document would then stand in for a document the principal is not shown.
pub fn edit_form_seed_from_page(page: &PageDetail, _default_locale: &str) -> EditFormSeed {
    let title = page
        .translation
        .as_ref()
        .and_then(|translation| translation.title.clone())
        .unwrap_or_default();
    let project_data_text = page
        .body
        .as_ref()
        .and_then(body_to_project_data)
        .map(|project| project_to_pretty_json(&project))
        .unwrap_or_else(|| default_project_data_text(title.as_str()));

    EditFormSeed {
        title,
        project_data_text,
    }
}

fn body_to_project_data(body: &crate::model::PageBody) -> Option<Value> {
    if let Some(project) = body.content_json.as_ref() {
        return Some(project.clone());
    }

    if body.format == PAGE_BUILDER_DOCUMENT_FORMAT {
        serde_json::from_str::<Value>(body.content.as_str()).ok()
    } else {
        None
    }
}

pub fn default_project_data(title: &str) -> Value {
    let normalized_title = normalize_ui_text(title);
    let title = normalized_title.as_deref().unwrap_or("New page");

    json!({
        "assets": [],
        "styles": [],
        "pages": [
            {
                "id": "main",
                "name": title,
                "component": {
                    "id": "root",
                    "type": "wrapper",
                    "components": [
                        {
                            "id": "heading",
                            "type": "heading",
                            "tagName": "h1",
                            "content": title
                        },
                        {
                            "id": "intro",
                            "type": "text",
                            "tagName": "p",
                            "content": "Build this page with Fly."
                        }
                    ]
                }
            }
        ]
    })
}

pub fn default_project_data_text(title: &str) -> String {
    project_to_pretty_json(&default_project_data(title))
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProjectDataParseError {
    #[error("Validation error: invalid project JSON ({0})")]
    InvalidJson(String),
    #[error("Validation error: project JSON root must be an object")]
    RootNotObject,
}

pub fn parse_project_data(raw: &str) -> Result<Value, ProjectDataParseError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(default_project_data(""));
    }

    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|error| ProjectDataParseError::InvalidJson(error.to_string()))?;

    if !parsed.is_object() {
        return Err(ProjectDataParseError::RootNotObject);
    }

    Ok(parsed)
}

fn project_to_pretty_json(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string())
}

/// Which surface of the Pages admin the route subpath names.
///
/// The module declares `all` and `new` as child pages, and the host renders one
/// module component for every one of them. The workspace is a single surface, so
/// the subpath decides which of its parts the operator asked for instead of
/// being ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PagesAdminSection {
    /// Landing workspace: create card, document list and the selected page.
    Workspace,
    /// `all`: the document list and the selected page, without the create card.
    All,
    /// `new`: only the create card — the page does not exist yet.
    New,
}

impl PagesAdminSection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::All => "all",
            Self::New => "new",
        }
    }

    /// The create card belongs to the landing workspace and to `new`.
    pub fn shows_create_card(self) -> bool {
        matches!(self, Self::Workspace | Self::New)
    }

    /// The document list (and its starter catalog) belongs to the workspaces
    /// that browse existing pages.
    pub fn shows_documents(self) -> bool {
        matches!(self, Self::Workspace | Self::All)
    }

    /// The selected-page workspace needs a selected page, which does not exist
    /// on the `new` route.
    pub fn shows_workspace(self) -> bool {
        matches!(self, Self::Workspace | Self::All)
    }
}

/// Map a route subpath onto the surface it names.
///
/// Unknown subpaths fall back to the landing workspace: a stale bookmark
/// renders the module instead of an empty page.
pub fn pages_admin_section_for_subpath(subpath: Option<&str>) -> PagesAdminSection {
    let Some(subpath) = subpath else {
        return PagesAdminSection::Workspace;
    };
    match subpath.trim_matches('/').split('/').next().unwrap_or("") {
        "all" => PagesAdminSection::All,
        "new" => PagesAdminSection::New,
        _ => PagesAdminSection::Workspace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_child_pages_select_their_own_surface() {
        assert_eq!(
            pages_admin_section_for_subpath(Some("all")),
            PagesAdminSection::All
        );
        assert_eq!(
            pages_admin_section_for_subpath(Some("new")),
            PagesAdminSection::New
        );
        assert_eq!(
            pages_admin_section_for_subpath(Some("all/42")),
            PagesAdminSection::All
        );
        assert_eq!(
            pages_admin_section_for_subpath(Some("")),
            PagesAdminSection::Workspace
        );
        assert_eq!(
            pages_admin_section_for_subpath(Some("unknown")),
            PagesAdminSection::Workspace
        );
        assert_eq!(
            pages_admin_section_for_subpath(None),
            PagesAdminSection::Workspace
        );
    }

    #[test]
    fn each_surface_renders_only_the_parts_it_owns() {
        assert!(PagesAdminSection::Workspace.shows_create_card());
        assert!(PagesAdminSection::Workspace.shows_documents());
        assert!(PagesAdminSection::Workspace.shows_workspace());

        // `all` browses what exists: no create card.
        assert!(!PagesAdminSection::All.shows_create_card());
        assert!(PagesAdminSection::All.shows_documents());
        assert!(PagesAdminSection::All.shows_workspace());

        // `new` creates: no list, no selected-page workspace.
        assert!(PagesAdminSection::New.shows_create_card());
        assert!(!PagesAdminSection::New.shows_documents());
        assert!(!PagesAdminSection::New.shows_workspace());
    }

    #[test]
    fn starter_project_uses_only_the_current_component_contract() {
        let project = default_project_data("Landing");
        assert_eq!(project["pages"][0]["component"]["id"], "root");
        assert!(project["pages"][0].get("frames").is_none());
        let rendered = serde_json::to_string(&project).expect("project JSON");
        assert!(
            !rendered.contains("<h1>"),
            "content must use typed components"
        );
        assert!(
            !rendered.contains("<p>"),
            "content must use typed components"
        );
    }

    #[test]
    fn channels_are_normalized_and_deduplicated() {
        assert_eq!(
            parse_channel_slugs("Web, mobile, web"),
            vec!["mobile".to_string(), "web".to_string()]
        );
    }

    #[test]
    fn slugify_produces_current_route_slugs() {
        assert_eq!(slugify("Hello, Current Pages!"), "hello-current-pages");
    }

    #[test]
    fn parse_project_data_returns_typed_error_for_invalid_json() {
        let err = parse_project_data("{not json").unwrap_err();
        assert!(matches!(err, ProjectDataParseError::InvalidJson(_)));
    }

    #[test]
    fn parse_project_data_returns_typed_error_for_non_object() {
        let err = parse_project_data("[\"array\"]").unwrap_err();
        assert_eq!(err, ProjectDataParseError::RootNotObject);
    }

    #[test]
    fn template_key_validation() {
        assert_eq!(validate_template_key("landing").unwrap(), "landing");
        assert_eq!(validate_template_key("MAIN_PAGE").unwrap(), "main_page");
        assert_eq!(
            validate_template_key("with-dash_123").unwrap(),
            "with-dash_123"
        );
        assert_eq!(
            validate_template_key("").unwrap_err(),
            TemplateValidationError::EmptyKey
        );
        assert_eq!(
            validate_template_key("bad key!").unwrap_err(),
            TemplateValidationError::InvalidCharacters
        );
    }

    #[test]
    fn layout_slots_preserve_order_and_reject_duplicate_symbols() {
        let mut layout = LayoutSlots::default();
        for id in ["menu", "notice"] {
            assert!(layout.add(LayoutSlot::Header, id.to_owned()));
        }
        assert!(!layout.add(LayoutSlot::Footer, "menu".into()));
        assert!(layout.add(LayoutSlot::Footer, "legal".into()));
        assert!(!layout.shift(LayoutSlot::Header, "menu", LayoutMove::Up));
        assert!(layout.shift(LayoutSlot::Header, "notice", LayoutMove::Up));
        assert_eq!(layout.ids(LayoutSlot::Header), ["notice", "menu"]);
        assert_eq!(layout.ids(LayoutSlot::Footer), ["legal"]);
        layout.remove(LayoutSlot::Header, "menu");
        assert!(layout.add(LayoutSlot::Footer, "menu".into()));
        assert_eq!(layout.ids(LayoutSlot::Footer), ["legal", "menu"]);
        assert!(!layout.all_symbols_present(&["legal", "menu"]));
        assert!(layout.all_symbols_present(&["notice", "legal", "menu"]));
    }

    #[test]
    fn symbol_id_and_content_validation() {
        assert_eq!(
            validate_symbol_id("Site.Header:main").unwrap(),
            "Site.Header:main"
        );
        assert_eq!(
            validate_symbol_id("").unwrap_err(),
            SymbolValidationError::EmptyId
        );
        assert_eq!(
            validate_symbol_id("bad symbol!").unwrap_err(),
            SymbolValidationError::InvalidCharacters
        );

        let valid_json = r#"{"type": "section", "components": []}"#;
        assert!(validate_symbol_content_json(valid_json).is_ok());
        assert!(matches!(
            validate_symbol_content_json("not json").unwrap_err(),
            SymbolValidationError::InvalidJson(_)
        ));
        assert_eq!(
            validate_symbol_content_json("[1, 2, 3]").unwrap_err(),
            SymbolValidationError::RootNotObject
        );
    }

    #[test]
    fn symbol_usage_matrix_computation_and_warning() {
        let templates = vec![
            crate::model::PageTemplateSummary {
                key: "default".to_string(),
                locale: "en".to_string(),
                header_symbol_ids: vec!["site-header".to_string()],
                footer_symbol_ids: vec!["site-footer".to_string()],
                revision: "observed-revision".into(),
            },
            crate::model::PageTemplateSummary {
                key: "landing".to_string(),
                locale: "en".to_string(),
                header_symbol_ids: vec!["site-header".to_string()],
                footer_symbol_ids: vec![],
                revision: "observed-revision".into(),
            },
        ];

        let header_usage =
            compute_symbol_usage("site-header", &templates, vec!["page-uuid-1".to_string()]);
        assert!(header_usage.is_used());
        assert!(!header_usage.can_delete_safely());
        assert_eq!(header_usage.total_dependents(), 3);
        assert_eq!(
            header_usage.dependent_templates,
            vec!["default".to_string(), "landing".to_string()]
        );
        assert_eq!(
            header_usage.dependent_page_ids,
            vec!["page-uuid-1".to_string()]
        );
        assert!(
            header_usage
                .deletion_warning()
                .unwrap()
                .contains("2 template(s): default, landing")
        );
        assert!(
            header_usage
                .deletion_warning()
                .unwrap()
                .contains("1 page(s)")
        );

        let unused_usage = compute_symbol_usage("promo-banner", &templates, vec![]);
        assert!(!unused_usage.is_used());
        assert!(unused_usage.can_delete_safely());
        assert_eq!(unused_usage.total_dependents(), 0);
        assert_eq!(unused_usage.deletion_warning(), None);
    }
}

pub(crate) const MAX_CREATE_TEMPLATE_KEY_LENGTH: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateValidationError {
    EmptyKey,
    InvalidCharacters,
    KeyTooLong,
    ReservedKey,
}

pub fn validate_template_key(key: &str) -> Result<String, TemplateValidationError> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(TemplateValidationError::EmptyKey);
    }
    if trimmed.len() > MAX_CREATE_TEMPLATE_KEY_LENGTH {
        return Err(TemplateValidationError::KeyTooLong);
    }
    if !trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(TemplateValidationError::InvalidCharacters);
    }
    if trimmed.eq_ignore_ascii_case("default") {
        return Err(TemplateValidationError::ReservedKey);
    }
    Ok(trimmed.to_ascii_lowercase())
}

// UI capacity follows the Pages layout service. The owning service independently
// validates requests from every transport against MAX_TEMPLATE_SECTIONS.
pub(crate) const LAYOUT_EDITOR_SLOT_CAPACITY: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LayoutSlot {
    Header,
    Footer,
}

#[derive(Clone, Copy)]
pub(crate) enum LayoutMove {
    Up,
    Down,
}

/// The page body is implicit and fixed between the two ordered symbol lists.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct LayoutSlots {
    pub(crate) header: Vec<String>,
    pub(crate) footer: Vec<String>,
}

impl LayoutSlots {
    pub(crate) fn ids(&self, slot: LayoutSlot) -> &[String] {
        match slot {
            LayoutSlot::Header => &self.header,
            LayoutSlot::Footer => &self.footer,
        }
    }

    fn ids_mut(&mut self, slot: LayoutSlot) -> &mut Vec<String> {
        match slot {
            LayoutSlot::Header => &mut self.header,
            LayoutSlot::Footer => &mut self.footer,
        }
    }

    pub(crate) fn contains(&self, id: &str) -> bool {
        self.header
            .iter()
            .chain(&self.footer)
            .any(|saved| saved == id)
    }

    pub(crate) fn has_capacity(&self, slot: LayoutSlot) -> bool {
        self.ids(slot).len() < LAYOUT_EDITOR_SLOT_CAPACITY
    }

    pub(crate) fn add(&mut self, slot: LayoutSlot, id: String) -> bool {
        if id.is_empty() || self.contains(&id) || !self.has_capacity(slot) {
            return false;
        }
        self.ids_mut(slot).push(id);
        true
    }

    pub(crate) fn remove(&mut self, slot: LayoutSlot, id: &str) {
        self.ids_mut(slot).retain(|saved| saved != id);
    }

    pub(crate) fn shift(&mut self, slot: LayoutSlot, id: &str, direction: LayoutMove) -> bool {
        let ids = self.ids_mut(slot);
        let Some(index) = ids.iter().position(|saved| saved == id) else {
            return false;
        };
        let next = match direction {
            LayoutMove::Up => index.checked_sub(1),
            LayoutMove::Down => index.checked_add(1).filter(|next| *next < ids.len()),
        };
        if let Some(next) = next {
            ids.swap(index, next);
            true
        } else {
            false
        }
    }

    pub(crate) fn all_symbols_present(&self, available: &[&str]) -> bool {
        self.header
            .iter()
            .chain(&self.footer)
            .all(|id| available.contains(&id.as_str()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolValidationError {
    EmptyId,
    IdTooLong,
    InvalidCharacters,
    InvalidJson(String),
    RootNotObject,
}

pub fn validate_symbol_id(id: &str) -> Result<String, SymbolValidationError> {
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err(SymbolValidationError::EmptyId);
    }
    if trimmed.len() > fly::MAXIMUM_IDENTIFIER_LENGTH {
        return Err(SymbolValidationError::IdTooLong);
    }
    fly::validate_identifier(trimmed).map_err(|_| SymbolValidationError::InvalidCharacters)?;
    Ok(trimmed.to_string())
}

pub fn validate_symbol_content_json(content: &str) -> Result<Value, SymbolValidationError> {
    let trimmed = content.trim();
    let parsed: Value = serde_json::from_str(trimmed)
        .map_err(|e| SymbolValidationError::InvalidJson(e.to_string()))?;
    if !parsed.is_object() {
        return Err(SymbolValidationError::RootNotObject);
    }
    Ok(parsed)
}

pub fn default_symbol_content_json(name: &str) -> String {
    let label = if name.trim().is_empty() {
        "Symbol Component"
    } else {
        name.trim()
    };
    format!(
        "{{\n  \"type\": \"section\",\n  \"classes\": [\"site-symbol-wrapper\"],\n  \"components\": [\n    {{\n      \"type\": \"text\",\n      \"content\": \"{label}\"\n    }}\n  ]\n}}"
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteSymbolUsageInfo {
    pub symbol_id: String,
    pub dependent_templates: Vec<String>,
    pub dependent_page_ids: Vec<String>,
}

impl SiteSymbolUsageInfo {
    pub fn is_used(&self) -> bool {
        !self.dependent_templates.is_empty() || !self.dependent_page_ids.is_empty()
    }

    pub fn total_dependents(&self) -> usize {
        self.dependent_templates.len() + self.dependent_page_ids.len()
    }

    pub fn can_delete_safely(&self) -> bool {
        !self.is_used()
    }

    pub fn deletion_warning(&self) -> Option<String> {
        if !self.is_used() {
            return None;
        }
        let mut parts = Vec::new();
        if !self.dependent_templates.is_empty() {
            parts.push(format!(
                "{} template(s): {}",
                self.dependent_templates.len(),
                self.dependent_templates.join(", ")
            ));
        }
        if !self.dependent_page_ids.is_empty() {
            parts.push(format!("{} page(s)", self.dependent_page_ids.len()));
        }
        Some(format!(
            "Symbol `{}` is referenced by {}. Deleting it will cause rendering errors or will be rejected by the server.",
            self.symbol_id,
            parts.join(" and ")
        ))
    }
}

pub fn compute_symbol_usage(
    symbol_id: &str,
    templates: &[crate::model::PageTemplateSummary],
    dependent_page_ids: Vec<String>,
) -> SiteSymbolUsageInfo {
    let mut dependent_templates: Vec<String> = templates
        .iter()
        .filter(|tpl| {
            tpl.header_symbol_ids.iter().any(|id| id == symbol_id)
                || tpl.footer_symbol_ids.iter().any(|id| id == symbol_id)
        })
        .map(|tpl| tpl.key.clone())
        .collect();
    dependent_templates.sort();
    dependent_templates.dedup();

    let mut pages = dependent_page_ids;
    pages.sort();
    pages.dedup();

    SiteSymbolUsageInfo {
        symbol_id: symbol_id.to_owned(),
        dependent_templates,
        dependent_page_ids: pages,
    }
}

#[cfg(test)]
mod starter_draft_tests {
    use super::*;

    #[test]
    fn recovery_preview_index_never_falls_back_to_first_page() {
        assert_eq!(starter_recovery_preview_index(" 2 ", Some(2)), Some(1));
        assert_eq!(starter_recovery_preview_index("1", None), Some(0));
        assert_eq!(starter_recovery_preview_index("0", Some(2)), None);
        assert_eq!(starter_recovery_preview_index("3", Some(2)), None);
        assert_eq!(starter_recovery_preview_index("2.0", None), None);
        assert_eq!(starter_recovery_preview_index("", None), None);
    }

    #[test]
    fn recovery_file_preserves_utf8_json_and_handles_the_size_boundary() {
        use StarterRecoveryFileError::*;
        let text = "{\"title\":\"Черновик\",\"pages\":[]}";
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(text.as_bytes());
        assert_eq!(starter_recovery_file_json(bytes).unwrap(), text);
        assert_eq!(starter_recovery_file_json(vec![0xff]), Err(NotUtf8));
        assert_eq!(
            starter_recovery_file_json(b"[]".to_vec()),
            Err(NotJsonObject)
        );
        assert_eq!(
            starter_recovery_file_json(b"{oops}".to_vec()),
            Err(NotJsonObject)
        );

        let mut exact = b"{}".to_vec();
        exact.resize(STARTER_RECOVERY_FILE_BYTES, b' ');
        assert_eq!(
            starter_recovery_file_json(exact.clone()).unwrap().len(),
            exact.len()
        );
        exact.push(b' ');
        assert_eq!(starter_recovery_file_json(exact), Err(TooLarge));
    }

    #[test]
    fn download_filename_distinguishes_saved_and_draft_without_path_characters() {
        assert_eq!(
            starter_json_filename("home", false),
            "starter-home-saved.json"
        );
        assert_eq!(
            starter_json_filename("brand:main", true),
            "starter-brand-main-draft.json"
        );
        assert_eq!(
            starter_json_filename("../", true),
            "starter-template-draft.json"
        );
        assert_eq!(starter_json_filename(&"a".repeat(200), false).len(), 147);
    }

    #[test]
    fn only_a_matching_saved_snapshot_clears_the_dirty_starter() {
        let project = |content| {
            fly::GrapesJsCodec::decode_value(json!({
                "pages": [{"id": "p", "component": {"type": "text", "content": content}}]
            }))
            .unwrap()
        };
        let saved = project("saved");
        let submitted = project("sent");
        let draft = project("edited while saving");

        assert!(!starter_body_is_dirty(None, None));
        assert!(!starter_body_is_dirty(Some(&saved), Some(&saved)));
        assert!(starter_body_is_dirty(Some(&submitted), Some(&saved)));
        assert!(starter_body_is_dirty(Some(&draft), Some(&submitted)));
        assert!(!starter_body_is_dirty(Some(&draft), Some(&draft)));
    }

    #[test]
    fn recovery_keeps_the_whole_blueprint_without_copying_shared_definitions() {
        let draft = json!({
            "pages": [
                {"id": "home", "component": {"type": "wrapper", "components": [
                    {"type": "default", "symbolId": "shared-header"}
                ]}},
                {"id": "contact", "component": {"type": "wrapper", "components": [
                    {"type": "text", "content": "Несохранённый текст"}
                ]}}
            ],
            "flySymbols": [{"id": "shared-header", "components": []}],
            "flySymbolsRevision": "catalog-only",
            "futureField": {"preserve": true}
        });
        let mut document = fly::GrapesJsCodec::decode_ref(&draft).unwrap();
        document.set_document_kind(fly::DocumentKind::StarterPreset);
        let before = fly::GrapesJsCodec::encode_value(&document).unwrap();
        let portable_json = starter_blueprint_json(&document).unwrap();
        assert!(!portable_json.contains('\n'));
        let exported: Value = serde_json::from_str(&portable_json).unwrap();

        let mut expected = before.clone();
        let fields = expected.as_object_mut().unwrap();
        fields.remove("flySymbols");
        fields.remove("flySymbolsRevision");
        assert_eq!(exported, expected);
        let restored = fly::GrapesJsCodec::decode_value(exported).unwrap();
        assert_eq!(restored.document_kind(), fly::DocumentKind::StarterPreset);
        assert!(fly::document_has_symbol_instances(&restored));
        assert_eq!(fly::GrapesJsCodec::encode_value(&document).unwrap(), before);
    }
}
