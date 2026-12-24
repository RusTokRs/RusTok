//! Contract tests verifying the architectural invariants and public API of `rustok-pages-admin`.

use crate::access::{effective_permissions_grant, pages_editor_permissions_from_effective};
use crate::browser_problem::{
    BROWSER_DOCUMENT_UNAVAILABLE_CODE, BROWSER_DRAFT_GENERATION_CONFLICT_CODE,
    BROWSER_PROJECT_HASH_CONFLICT_CODE, BROWSER_REVISION_CONFLICT_CODE,
};
use crate::core::{
    SiteSymbolUsageInfo, SymbolValidationError, TemplateValidationError, compute_symbol_usage,
    validate_symbol_id, validate_template_key,
};
use crate::model::PageTemplateSummary;
use fly_ui::CapabilityState;

const CRATE_API_DOC: &str = include_str!("../CRATE_API.md");

#[test]
fn crate_api_markdown_contains_all_mandatory_contract_sections() {
    let required_sections = [
        "## Minimum Contract Set",
        "## Platform Capability Bindings",
        "## Domain Collaborations",
        "## Public surface",
        "### Input DTOs/Commands",
        "### Domain Invariants",
        "### Events / Outbox Side Effects",
        "### Errors / Failure Codes",
    ];

    for section in required_sections {
        assert!(
            CRATE_API_DOC.contains(section),
            "CRATE_API.md must contain mandatory section: `{section}`"
        );
    }
}

#[test]
fn effective_permission_contract_enforces_least_privilege() {
    // A Pages manage grant implies every editor capability
    assert_eq!(
        pages_editor_permissions_from_effective(&["pages:manage".to_string()]),
        CapabilityState::full()
    );

    // Update plus publish grants receive full permissions
    assert_eq!(
        pages_editor_permissions_from_effective(&[
            "pages:update".to_string(),
            "pages:publish".to_string(),
        ]),
        CapabilityState::full()
    );

    // The Page Builder's Publish port saves the working copy, not the
    // public artifact. Update can edit/save but is not a publication grant.
    let author_grants = ["pages:update".to_string()];
    let author = pages_editor_permissions_from_effective(&author_grants);
    assert!(author.edit);
    assert!(author.properties);
    assert!(author.assets);
    assert!(author.publish);
    assert!(!effective_permissions_grant(
        &author_grants,
        "pages:publish"
    ));
    assert_eq!(
        pages_editor_permissions_from_effective(&["pages:publish".to_string()]),
        CapabilityState::read_only()
    );

    // Permissions outside the Pages resource, missing snapshots, and
    // malformed entries fail closed to read-only
    assert_eq!(
        pages_editor_permissions_from_effective(&["products:manage".to_string()]),
        CapabilityState::read_only()
    );
    assert_eq!(
        pages_editor_permissions_from_effective(&[]),
        CapabilityState::read_only()
    );
    assert_eq!(
        pages_editor_permissions_from_effective(&["pages".to_string()]),
        CapabilityState::read_only()
    );
}

#[test]
fn selected_starter_requires_an_exact_catalog_key() {
    let item = crate::model::PageStarterSummary {
        key: "team".into(),
        name: "Team".into(),
        category: "about".into(),
        description: None,
        thumbnail_url: None,
        default_template_key: "default".into(),
        revision: Some("revision".into()),
    };
    assert_eq!(
        crate::core::selected_page_starter(std::slice::from_ref(&item), "team"),
        Some(item)
    );
    assert!(crate::core::selected_page_starter(&[], "blank").is_none());
}

#[test]
fn symbol_usage_contract_prevents_unsafe_deletion() {
    let templates = vec![PageTemplateSummary {
        key: "landing".to_string(),
        locale: "en".to_string(),
        header_symbol_ids: vec!["site-header".to_string()],
        footer_symbol_ids: vec!["site-footer".to_string()],
        revision: "observed-revision".into(),
    }];

    // Symbol referenced in template
    let usage: SiteSymbolUsageInfo = compute_symbol_usage("site-header", &templates, vec![]);
    assert!(usage.is_used());
    assert!(!usage.can_delete_safely());
    assert!(usage.deletion_warning().is_some());

    // Symbol not referenced
    let unused = compute_symbol_usage("unused-promo", &templates, vec![]);
    assert!(!unused.is_used());
    assert!(unused.can_delete_safely());
    assert!(unused.deletion_warning().is_none());
}

#[test]
fn template_and_symbol_validation_contracts() {
    // Template key bounds
    assert_eq!(validate_template_key("landing").unwrap(), "landing");
    for reserved in ["default", "DEFAULT"] {
        assert_eq!(
            validate_template_key(reserved).unwrap_err(),
            TemplateValidationError::ReservedKey
        );
    }
    assert_eq!(
        validate_template_key("").unwrap_err(),
        TemplateValidationError::EmptyKey
    );
    assert_eq!(
        validate_template_key("invalid key!").unwrap_err(),
        TemplateValidationError::InvalidCharacters
    );

    // Symbol ID bounds
    assert_eq!(validate_symbol_id("my-symbol").unwrap(), "my-symbol");
    assert_eq!(
        validate_symbol_id("").unwrap_err(),
        SymbolValidationError::EmptyId
    );
    assert_eq!(
        validate_symbol_id("bad id!").unwrap_err(),
        SymbolValidationError::InvalidCharacters
    );
}

#[test]
fn stable_problem_detail_conflict_codes() {
    assert_eq!(BROWSER_REVISION_CONFLICT_CODE, "REVISION_CONFLICT");
    assert_eq!(BROWSER_PROJECT_HASH_CONFLICT_CODE, "PROJECT_HASH_CONFLICT");
    assert_eq!(
        BROWSER_DRAFT_GENERATION_CONFLICT_CODE,
        "DRAFT_GENERATION_CONFLICT"
    );
    assert_eq!(BROWSER_DOCUMENT_UNAVAILABLE_CODE, "DOCUMENT_UNAVAILABLE");
}

#[test]
fn starter_metadata_update_uses_required_revision_and_no_document() {
    let input = crate::model::PageStarterMetadataUpdate {
        key: "team".into(),
        category: "custom".into(),
        name: "Team".into(),
        description: None,
        thumbnail_url: None,
        default_template_key: "default".into(),
        expected_revision: "observed-revision".into(),
    };
    let value = serde_json::to_value(&input).expect("serialize metadata");
    assert_eq!(value["expectedRevision"], "observed-revision");
    assert_eq!(value["defaultTemplateKey"], "default");
    assert!(value.get("contentJson").is_none());
    assert!(value.get("thumbnailUrl").is_none());
    let clear = crate::model::PageStarterMetadataUpdate {
        thumbnail_url: Some(None),
        ..input.clone()
    };
    assert_eq!(
        serde_json::to_value(clear).unwrap().get("thumbnailUrl"),
        Some(&serde_json::Value::Null)
    );
    let replace = crate::model::PageStarterMetadataUpdate {
        thumbnail_url: Some(Some("https://cdn.example.com/cover.png".into())),
        ..input
    };
    assert_eq!(
        serde_json::to_value(replace).unwrap()["thumbnailUrl"],
        "https://cdn.example.com/cover.png"
    );
}

#[test]
fn selected_layout_must_be_in_the_exact_catalog_snapshot() {
    let keys = vec!["default".to_string(), "site".to_string()];
    assert!(crate::core::selected_layout_available(&keys, "site"));
    assert!(!crate::core::selected_layout_available(&keys, "SITE"));
    assert!(!crate::core::selected_layout_available(&[], "default"));
}

#[test]
fn changing_page_resets_document_draft_and_article_search_in_the_same_update() {
    use crate::core::{
        BLOG_ARTICLE_TITLE_QUERY_KEY, DOCUMENT_LOCALE_QUERY_KEY, FLY_DRAFT_QUERY_KEY,
        page_selection_query_update,
    };
    let page_key = rustok_ui_core::AdminQueryKey::PageId.as_str().to_string();
    assert_eq!(
        page_selection_query_update(Some("new-page".to_string())),
        vec![
            (page_key.clone(), Some("new-page".to_string())),
            (DOCUMENT_LOCALE_QUERY_KEY.to_string(), None),
            (FLY_DRAFT_QUERY_KEY.to_string(), None),
            (BLOG_ARTICLE_TITLE_QUERY_KEY.to_string(), None),
        ]
    );
    assert_eq!(
        page_selection_query_update(None),
        vec![
            (page_key, None),
            (DOCUMENT_LOCALE_QUERY_KEY.to_string(), None),
            (FLY_DRAFT_QUERY_KEY.to_string(), None),
            (BLOG_ARTICLE_TITLE_QUERY_KEY.to_string(), None),
        ]
    );
}

#[cfg(feature = "ssr")]
#[test]
fn symbol_report_link_names_the_document_locale_and_no_editor_session() {
    use crate::core::saved_translation_preview_href;
    let page = "7d4c48cf-f10e-46cf-9755-fbb1d33a7217";
    assert_eq!(
        saved_translation_preview_href(page, "pt_BR").as_deref(),
        Some("/api/admin/pages/7d4c48cf-f10e-46cf-9755-fbb1d33a7217/preview?locale=pt-BR"),
    );
    assert!(saved_translation_preview_href("../preview", "pt-BR").is_none());
    assert!(saved_translation_preview_href(page, "en&draft=some-token").is_none());
}

#[test]
fn translation_link_sets_document_scope_without_another_translations_draft() {
    assert_eq!(
        crate::core::page_document_href("home", "fr-CA"),
        "?page_id=home&pages_document_locale=fr-CA"
    );
}

#[test]
fn page_list_links_preserve_filter_and_pagination_without_carrying_a_draft() {
    use crate::core::{list_page_number, page_list_href};
    assert_eq!(list_page_number(Some("0")), 1);
    assert_eq!(list_page_number(Some("4294967296")), 1);
    assert_eq!(list_page_number(Some("2")), 2);
    assert_eq!(
        page_list_href(1, true, None),
        "?pages_unpublished_edits=true"
    );
    assert_eq!(
        page_list_href(2, true, Some("example")),
        "?page_id=example&pages_list_page=2&pages_unpublished_edits=true"
    );
}

#[test]
fn layout_blockers_links_keep_exact_key_locale_and_cursor() {
    let href = crate::core::layout_blockers_href("Site:Main", "fr-CA", Some("next"));
    assert!(href.starts_with("/modules/pages?"));
    assert!(href.contains("pages_layout_blockers_key=Site%3AMain"));
    assert!(href.contains("pages_layout_blockers_locale=fr-CA"));
    assert!(href.contains("pages_layout_blockers_after=next"));
    assert!(href.ends_with("#layout-deletion-blockers"));
    assert!(crate::core::page_workspace_href("home", None).ends_with("?page_id=home"));
    assert!(
        crate::core::page_workspace_href("home", Some("it")).contains("pages_document_locale=it")
    );
}

#[test]
fn starter_layout_shortcut_requires_a_different_exact_available_key() {
    let keys = ["default".to_owned(), "Site:Main".to_owned()];
    assert_eq!(
        crate::core::suggested_layout_choice(&keys, "Site:Main", "default"),
        Some("Site:Main")
    );
    assert_eq!(
        crate::core::suggested_layout_choice(&keys, "site:main", "default"),
        None
    );
    assert_eq!(
        crate::core::suggested_layout_choice(&keys, "Site:Main", "Site:Main"),
        None
    );
    assert_eq!(
        crate::core::suggested_layout_choice(&[], "Site:Main", "default"),
        None
    );
}
