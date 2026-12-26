//! # rustok-pages-admin
//!
//! SSR-first Leptos admin UI package for the `rustok-pages` CMS static pages module.
//!
//! Provides the canonical `PagesAdmin` and `TemplatesAdmin` root views, visual page builder integration,
//! SSR draft session stores, browser intent dispatch bridge, and page metadata property panels.

#![recursion_limit = "256"]

mod access;
#[cfg(not(target_arch = "wasm32"))]
mod blog_editorial_settings;
mod browser_intent;
mod browser_problem;
mod builder;
#[cfg(test)]
mod builder_contract;
mod builder_rollout_settings;
mod composition;
#[cfg(test)]
mod contract_tests;
mod contribution_browser_intent;
mod contributions;
mod core;
mod homepage_admin;
mod homepage_page_picker;
mod homepage_retry_identity;
mod homepage_web_routing;
mod i18n;
#[cfg(feature = "inline-edit-launch")]
mod inline_edit_launch;
mod layout_slots_editor;
mod layout_usage;
mod metadata_properties;
mod model;
#[cfg(feature = "ssr")]
mod native_layout;
#[cfg(feature = "ssr")]
mod native_layout_assignment;
#[cfg(feature = "ssr")]
mod native_symbol_text;
mod preview;
mod rollback_control;
#[cfg(not(target_arch = "wasm32"))]
mod shop_catalog_settings;
#[cfg(not(target_arch = "wasm32"))]
pub use blog_editorial_settings::{
    BlogArticleDirectory, BlogArticleDirectoryFuture, BlogArticleOption, BlogCategoryDirectory,
    BlogCategoryDirectoryFuture, BlogCategoryOption, BlogTagDirectory, BlogTagDirectoryFuture,
    BlogTagOption,
};
mod standalone_metadata;
mod starter_admin;
mod starter_editor;
#[cfg(target_arch = "wasm32")]
mod starter_json_download;
#[cfg(target_arch = "wasm32")]
mod starter_json_file;
#[cfg(target_arch = "wasm32")]
mod starter_leave_guard;
mod starter_recovery;
mod symbol_workspace;
pub mod templates_admin;
mod transport;

use composition::PagesAdmin as PagesWorkspace;
#[cfg(feature = "inline-edit-launch")]
use inline_edit_launch::PagesInlineEditLaunch;
use leptos::prelude::*;
use leptos_ui_routing::use_route_query_value;
use metadata_properties::pages_metadata_property_runtime;
use rollback_control::PagesRollbackControl;
use rustok_auth_ui::ui::leptos::hooks::{use_tenant, use_token};
use rustok_ui_core::{AdminQueryKey, UiRouteContext};
use standalone_metadata::PagesPublishedMetadataSurface;

pub use access::{
    effective_permissions_grant, pages_editor_capability_policy,
    pages_editor_capability_policy_from_effective, pages_editor_permissions_from_effective,
    pages_editor_provider_state,
};
pub use browser_intent::{
    PagesBrowserIntentError, PagesBrowserIntentResponse, pages_browser_default_durable_store,
    pages_browser_draft_store, set_pages_browser_draft_store,
};
pub use browser_problem::PagesBrowserIntentProblem;
pub use builder::PagesBuilderSaveSnapshot;
pub use builder_rollout_settings::{
    PagesBuilderRolloutSnapshot, PagesBuilderRolloutSnapshotError,
    fetch_pages_builder_rollout_snapshot, pages_editor_capabilities_for_rollout,
    pages_editor_capabilities_for_snapshot,
};
pub use contribution_browser_intent::{
    PagesBrowserIntentAccessError, dispatch_pages_browser_intent,
    dispatch_pages_browser_intent_with_capabilities, dispatch_pages_browser_intent_with_sections,
    dispatch_pages_browser_intent_with_store,
    dispatch_pages_browser_intent_with_store_and_capabilities, pages_intent_uses_blog_editorial,
    pages_intent_uses_forum_workspace, pages_intent_uses_shop_catalog, pages_palette_block_access,
};
pub use contributions::{
    FLY_BUILTIN_PROVIDER, FLY_BUILTIN_PROVIDER_VERSION, PAGES_BUILDER_CAPABILITIES,
    PAGES_LANDING_BLOCK_CAPABILITIES, PAGES_LANDING_BLOCK_IDS,
    PAGES_LANDING_BLOCKS_CONTRIBUTION_ID, PAGES_METADATA_CAPABILITIES,
    PAGES_METADATA_COMPONENT_TYPE, PAGES_METADATA_CONTRIBUTION_ID,
    PAGES_METADATA_PROPERTY_EDITOR_ID, PAGES_MODULE_ID, PAGES_OWNER_PROVIDER,
    PAGES_OWNER_PROVIDER_VERSION, PagesSectionBlockAdmission,
    build_pages_admin_contribution_registry, pages_admin_contribution_policy,
    pages_contribution_manifest, pages_landing_blocks_contribution, pages_metadata_contribution,
    pages_metadata_property_schema, pages_shop_catalog_modules_enabled,
};
pub use core::DOCUMENT_LOCALE_QUERY_KEY;
pub use core::{LAYOUT_DRAFT_PREVIEW_PATH, PAGE_LAYOUT_ASSIGNMENT_PATH};
pub use fly_browser::{
    BrowserIntentEnvelope, FLY_CSRF_HEADER_NAME, csrf_secret_from_access_token, derive_csrf_token,
    verify_csrf_token,
};
#[cfg(feature = "ssr")]
pub use native_layout::{
    NATIVE_LAYOUT_EDIT_PATH, NATIVE_LAYOUT_FORM_LIMIT, NativeLayoutEditorMounted,
    edit_native_layout,
};
#[cfg(feature = "ssr")]
pub use native_layout_assignment::{
    PAGE_LAYOUT_ASSIGNMENT_FORM_LIMIT, edit_layout_assignment, save_layout_assignment,
};
#[cfg(feature = "ssr")]
pub use native_symbol_text::{
    NATIVE_SYMBOL_TEXT_FORM_LIMIT, NATIVE_SYMBOL_TEXT_PREVIEW_PATH, NATIVE_SYMBOL_TEXT_SAVE_PATH,
    NativeSymbolTextEditorMounted, preview_native_symbol_text, save_native_symbol_text,
};
#[cfg(feature = "ssr")]
pub use preview::{
    PREVIEW_FRAME_ANCESTORS, PreviewError, pages_server_preview_policy,
    pages_server_preview_response, render_saved_locale_preview, render_server_preview,
};
pub use preview::{PagesServerPreview, pages_server_preview_store};
pub use rustok_page_builder_admin::{DraftSessionOwner, SsrDraftSessionStore};
#[cfg(not(target_arch = "wasm32"))]
pub use shop_catalog_settings::{
    ShopCategoryDirectory, ShopCategoryDirectoryFuture, ShopCategoryOption,
};
#[cfg(feature = "ssr")]
pub use transport::fetch_layout_draft_preview;

#[component]
pub fn PagesAdmin() -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let is_homepage_workspace = route_context.subpath() == Some("homepages");
    let default_locale = route_context.locale.unwrap_or_else(|| "en".to_string());
    if is_homepage_workspace {
        return view! { <homepage_admin::HomepageAdmin locale=default_locale /> }.into_any();
    }
    let selected_page = use_route_query_value(AdminQueryKey::PageId.as_str());
    let token = use_token();
    let tenant = use_tenant();
    let refresh_generation = RwSignal::new(0_u64);

    let document_locale = use_route_query_value(DOCUMENT_LOCALE_QUERY_KEY);
    let metadata_page = selected_page;
    let metadata_token = token;
    let metadata_tenant = tenant;
    let metadata_default_locale = default_locale.clone();
    let metadata_refresh = refresh_generation;
    let metadata_runtime = pages_metadata_property_runtime(
        move || PagesBuilderSaveSnapshot {
            token: metadata_token.get_untracked(),
            tenant_slug: metadata_tenant.get_untracked(),
            page_id: metadata_page.get_untracked().unwrap_or_default(),
            document_locale: document_locale.get_untracked(),
            default_locale: metadata_default_locale.clone(),
            owner: None,
        },
        move |_page| {
            metadata_refresh.update(|generation| *generation = generation.wrapping_add(1));
        },
    );
    provide_context(metadata_runtime);

    let on_rolled_back = Callback::new(move |()| {
        refresh_generation.update(|generation| *generation = generation.wrapping_add(1));
    });

    #[cfg(feature = "inline-edit-launch")]
    let inline_edit_launch = view! {
        <PagesInlineEditLaunch selected_page />
    }
    .into_any();
    #[cfg(not(feature = "inline-edit-launch"))]
    let inline_edit_launch = ().into_any();

    view! {
        <div class="space-y-4">
            <PagesRollbackControl on_rolled_back />
            <PagesPublishedMetadataSurface refresh_generation />
            {inline_edit_launch}
            {move || {
                let generation = refresh_generation.get();
                view! {
                    <div data-pages-rollback-generation=generation>
                        <PagesWorkspace />
                    </div>
                }
            }}
        </div>
    }
    .into_any()
}
