//! Native form adapter for creating, arranging and deleting Pages layouts.

use axum::{
    Extension, Form,
    http::{StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use leptos::prelude::*;
use leptos_ui_routing::use_route_query_value;
use rustok_auth_ui::{model::AuthSession, ui::leptos::ServerAuthSnapshot};
use rustok_ui_core::{UiRouteContext, encode_ui_query_pairs};
use rustok_ui_leptos::{Button, ButtonVariant, Input, Select, SelectOption, Size};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

use crate::{
    core::{
        LAYOUT_EDITOR_SLOT_CAPACITY, LayoutMove, LayoutSlot, LayoutSlots,
        MAX_CREATE_TEMPLATE_KEY_LENGTH, layout_draft_preview_href, validate_template_key,
    },
    effective_permissions_grant, i18n,
    model::PageTemplateSummary,
    transport,
};

pub const NATIVE_LAYOUT_EDIT_PATH: &str = "/api/admin/pages/layout/edit";
// Bounds the form independently of the GraphQL transport. The Pages service
// still validates every write, including its limit of 16 sections per slot.
pub const NATIVE_LAYOUT_FORM_LIMIT: usize = 16 * 1024;
const LOCALE_QUERY: &str = "pages_layout_edit_locale";
const KEY_QUERY: &str = "pages_layout_edit_key";
const NEW_QUERY: &str = "pages_layout_edit_new";
const ANCHOR: &str = "site-layout-editor";

#[derive(Clone, Copy)]
pub struct NativeLayoutEditorMounted;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeLayoutForm {
    tenant: String,
    csrf: String,
    locale: String,
    key: String,
    revision: String,
    header: String,
    footer: String,
    ui_locale: Option<String>,
    pick_header: Option<String>,
    pick_footer: Option<String>,
    command: String,
}

/// A submitted existing layout never falls back to create mode when its
/// revision is empty, invalid or no longer present in the catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayoutOrigin {
    New,
    Saved(uuid::Uuid),
}

impl LayoutOrigin {
    fn parse(value: &str) -> Option<Self> {
        if value == "new" {
            return Some(Self::New);
        }
        let revision = uuid::Uuid::parse_str(value).ok()?;
        (!revision.is_nil()).then_some(Self::Saved(revision))
    }

    fn expected_revision(self) -> Option<String> {
        match self {
            Self::New => None,
            Self::Saved(revision) => Some(revision.to_string()),
        }
    }

    fn form_value(self) -> String {
        self.expected_revision().unwrap_or_else(|| "new".to_owned())
    }

    fn save_key(self, key: &str, layouts: &[PageTemplateSummary]) -> Result<String, LayoutProblem> {
        match self {
            Self::New => {
                let key = validate_template_key(key).map_err(|_| LayoutProblem::InvalidKey)?;
                if layouts.iter().any(|layout| layout.key == key) {
                    return Err(LayoutProblem::KeyTaken);
                }
                Ok(key)
            }
            Self::Saved(_) => Ok(key.to_owned()),
        }
    }
}

const REVIEW_COPY_COMMAND: &str = "review-copy";
const RELOAD_DRAFT_CATALOG_COMMAND: &str = "reload-draft-catalog";

fn begin_layout_copy(input: &mut NativeLayoutForm, origin: LayoutOrigin) -> Option<LayoutOrigin> {
    if !matches!(origin, LayoutOrigin::Saved(_)) {
        return None;
    }
    input.key.clear();
    Some(LayoutOrigin::New)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct CatalogSymbol {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct LayoutEditorData {
    layouts: Vec<PageTemplateSummary>,
    symbols: Vec<CatalogSymbol>,
}

async fn load_editor_data(
    session: &AuthSession,
    locale: &str,
    include_symbols: bool,
) -> Result<LayoutEditorData, LayoutProblem> {
    let token = Some(session.token.clone());
    let tenant = Some(session.tenant.clone());
    let layouts = transport::fetch_page_templates(token.clone(), tenant.clone(), locale.to_owned())
        .await
        .map_err(|_| LayoutProblem::Catalog)?;
    let symbols = if include_symbols {
        transport::fetch_layout_symbol_options(token, tenant, locale.to_owned())
            .await
            .map_err(|_| LayoutProblem::Catalog)?
            .into_iter()
            .filter(|symbol| symbol.locale == locale)
            .map(|symbol| CatalogSymbol {
                name: symbol.name.unwrap_or_else(|| symbol.symbol_id.clone()),
                id: symbol.symbol_id,
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(LayoutEditorData {
        layouts: layouts
            .into_iter()
            .filter(|layout| layout.locale == locale)
            .collect(),
        symbols,
    })
}

fn layout_address(locale: &str, key: Option<&str>) -> String {
    let mut pairs = vec![(LOCALE_QUERY, locale)];
    if let Some(key) = key {
        pairs.push((KEY_QUERY, key));
    }
    layout_query_address(&pairs)
}

fn new_layout_address(locale: &str) -> String {
    layout_query_address(&[(LOCALE_QUERY, locale), (NEW_QUERY, "true")])
}

fn layout_query_address(pairs: &[(&str, &str)]) -> String {
    let base = UiRouteContext::default().admin_module_route_base("pages");
    format!("{base}?{}#{ANCHOR}", encode_ui_query_pairs(pairs))
}

fn locale_key(locale: &str) -> Option<String> {
    rustok_api::TenantLocale::new(locale)
        .ok()
        .map(rustok_api::TenantLocale::into_inner)
}

fn split_slots(value: &str) -> Vec<String> {
    if value.is_empty() {
        Vec::new()
    } else {
        value.split(',').map(str::to_owned).collect()
    }
}

fn form_slots(header: &str, footer: &str) -> Option<LayoutSlots> {
    let slots = LayoutSlots {
        header: split_slots(header),
        footer: split_slots(footer),
    };
    let mut seen = BTreeSet::new();
    if slots.header.len() > LAYOUT_EDITOR_SLOT_CAPACITY
        || slots.footer.len() > LAYOUT_EDITOR_SLOT_CAPACITY
        || !slots
            .header
            .iter()
            .chain(&slots.footer)
            .all(|id| fly::validate_identifier(id).is_ok() && seen.insert(id.as_str()))
    {
        return None;
    }
    Some(slots)
}

fn saved_slots(layout: &PageTemplateSummary) -> LayoutSlots {
    LayoutSlots {
        header: layout.header_symbol_ids.clone(),
        footer: layout.footer_symbol_ids.clone(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayoutProblem {
    Invalid,
    InvalidKey,
    KeyTaken,
    Catalog,
    MissingLayout,
    Conflict,
    MissingSymbol,
    SaveUnconfirmed,
    InUse,
    DeleteUnconfirmed,
}

impl LayoutProblem {
    fn status(self) -> StatusCode {
        match self {
            Self::Invalid | Self::InvalidKey | Self::MissingSymbol => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            Self::MissingLayout | Self::Conflict | Self::KeyTaken | Self::InUse => {
                StatusCode::CONFLICT
            }
            Self::Catalog | Self::SaveUnconfirmed | Self::DeleteUnconfirmed => {
                StatusCode::BAD_GATEWAY
            }
        }
    }

    fn copy(self, locale: Option<&str>) -> String {
        let (key, fallback) = match self {
            Self::Invalid => (
                "pages.nativeLayout.invalid",
                "Choose an available symbol or a valid position.",
            ),
            Self::InvalidKey => (
                "pages.nativeLayout.invalidKey",
                "Use 1–64 letters A–Z, digits, hyphens or underscores. Keys are saved in lowercase; default is reserved.",
            ),
            Self::KeyTaken => (
                "pages.nativeLayout.keyTaken",
                "A layout with this key already exists in this locale. Choose another key; your sections are still here.",
            ),
            Self::Catalog => (
                "pages.layoutEditor.catalogUnavailable",
                "The symbol catalog could not be loaded. Saving is disabled.",
            ),
            Self::MissingLayout => (
                "pages.nativeLayout.missingLayout",
                "This layout no longer exists in this locale. You can save the draft as a new layout.",
            ),
            Self::Conflict => (
                "pages.nativeLayout.conflict",
                "This layout changed in another editor. Reopen the current version or save your draft as a new layout.",
            ),
            Self::MissingSymbol => (
                "pages.layoutEditor.missing",
                "Remove unavailable symbols or restore them in this locale before saving.",
            ),
            Self::SaveUnconfirmed => (
                "pages.nativeLayout.saveUnconfirmed",
                "The save was not confirmed. Check the current version before trying again.",
            ),
            Self::InUse => (
                "pages.nativeLayout.inUse",
                "A page still uses this layout key. Drafts and other locales can also prevent deletion.",
            ),
            Self::DeleteUnconfirmed => (
                "pages.nativeLayout.deleteUnconfirmed",
                "Deletion was not confirmed. Check the current catalog before trying again.",
            ),
        };
        i18n::t(locale, key, fallback)
    }
}

fn apply_slot_command(
    draft: &mut LayoutSlots,
    input: &NativeLayoutForm,
    symbols: &[CatalogSymbol],
) -> Result<(), LayoutProblem> {
    // Colons may appear inside a Fly ID. Only the two protocol separators
    // are split; the last field is the full case-sensitive identifier.
    let mut parts = input.command.splitn(3, ':');
    let verb = parts.next().ok_or(LayoutProblem::Invalid)?;
    let slot = match parts.next() {
        Some("header") => LayoutSlot::Header,
        Some("footer") => LayoutSlot::Footer,
        _ => return Err(LayoutProblem::Invalid),
    };
    let changed = match (verb, parts.next()) {
        ("add", None) => {
            let id = match slot {
                LayoutSlot::Header => input.pick_header.as_deref(),
                LayoutSlot::Footer => input.pick_footer.as_deref(),
            };
            id.filter(|id| symbols.iter().any(|symbol| symbol.id == *id))
                .is_some_and(|id| draft.add(slot, id.to_owned()))
        }
        ("up", Some(id)) => draft.shift(slot, id, LayoutMove::Up),
        ("down", Some(id)) => draft.shift(slot, id, LayoutMove::Down),
        ("remove", Some(id)) if draft.ids(slot).iter().any(|item| item == id) => {
            draft.remove(slot, id);
            true
        }
        _ => false,
    };
    changed.then_some(()).ok_or(LayoutProblem::Invalid)
}

fn native_response(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

fn verified_manager(auth: ServerAuthSnapshot) -> Result<AuthSession, StatusCode> {
    let (Some(session), Some(user)) = (auth.session, auth.user) else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    if user.email_verification_required
        || !effective_permissions_grant(&user.permissions, "pages:manage")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(session)
}

pub async fn edit_native_layout(
    Extension(auth): Extension<ServerAuthSnapshot>,
    Form(mut input): Form<NativeLayoutForm>,
) -> Response {
    let session = match verified_manager(auth) {
        Ok(session) => session,
        Err(status) => {
            return native_response((status, "A verified Pages manager session is required."));
        }
    };
    let csrf = crate::csrf_secret_from_access_token(&session.token);
    if session.tenant != input.tenant
        || !csrf.is_some_and(|secret| crate::verify_csrf_token(&secret, &input.csrf))
    {
        return native_response((
            StatusCode::FORBIDDEN,
            "Reopen the editor in the original workspace.",
        ));
    }
    let (Some(locale), Some(mut draft), Some(origin)) = (
        locale_key(&input.locale),
        form_slots(&input.header, &input.footer),
        LayoutOrigin::parse(&input.revision),
    ) else {
        return native_response((StatusCode::BAD_REQUEST, "Invalid native layout form."));
    };
    if matches!(origin, LayoutOrigin::Saved(_))
        && (input.key == "default" || fly::validate_identifier(&input.key).is_err())
    {
        return native_response((StatusCode::BAD_REQUEST, "Invalid native layout form."));
    }

    let reviewing_copy = input.command == REVIEW_COPY_COMMAND;
    let reloading_draft = input.command == RELOAD_DRAFT_CATALOG_COMMAND;
    if reloading_draft && origin != LayoutOrigin::New {
        return native_response((StatusCode::BAD_REQUEST, "Reopen the saved layout."));
    }
    let deletion_command = matches!(
        input.command.as_str(),
        "review-delete" | "confirm-delete" | "cancel-delete"
    );
    if deletion_command && origin == LayoutOrigin::New {
        return native_response((
            StatusCode::BAD_REQUEST,
            "Only saved layouts can be deleted.",
        ));
    }

    let (layouts, symbols, mut problem) = match load_editor_data(&session, &locale, true).await {
        Ok(data) => (data.layouts, data.symbols, None),
        Err(problem) => (Vec::new(), Vec::new(), Some(problem)),
    };
    // Copying is a draft transition, not a catalog mutation. Resolve it
    // before comparing the source revision so stale/deleted edits can be rescued.
    // If the catalog is unavailable, keep the source form usable for another attempt.
    let origin = match (reviewing_copy, problem.is_none(), origin) {
        (true, _, LayoutOrigin::New) => {
            return native_response((
                StatusCode::BAD_REQUEST,
                "Only saved layout drafts can be copied.",
            ));
        }
        (true, true, source) => {
            let Some(copy) = begin_layout_copy(&mut input, source) else {
                return native_response((StatusCode::BAD_REQUEST, "Invalid native layout form."));
            };
            copy
        }
        _ => origin,
    };
    let current = if problem.is_none() {
        if let LayoutOrigin::Saved(revision) = origin {
            let item = layouts.iter().find(|layout| layout.key == input.key);
            problem = match item {
                None => Some(LayoutProblem::MissingLayout),
                Some(layout) if layout.revision != revision.to_string() => {
                    Some(LayoutProblem::Conflict)
                }
                _ => None,
            };
            item
        } else {
            None
        }
    } else {
        None
    };
    let mut blocked = problem.is_some();
    if reloading_draft
        && !blocked
        && origin.save_key(&input.key, &layouts) == Err(LayoutProblem::KeyTaken)
    {
        problem = Some(LayoutProblem::KeyTaken);
    }
    let mut confirm_delete = false;
    if !blocked && !reviewing_copy && !reloading_draft {
        if input.command == "review-delete" {
            confirm_delete = true;
        } else if input.command == "confirm-delete" {
            let LayoutOrigin::Saved(revision) = origin else {
                return native_response((
                    StatusCode::BAD_REQUEST,
                    "Only saved layouts can be deleted.",
                ));
            };
            let result = transport::delete_page_template(
                Some(session.token),
                Some(session.tenant),
                input.key.clone(),
                locale.clone(),
                revision.to_string(),
            )
            .await;
            match result {
                Ok(()) => return native_response(Redirect::to(&layout_address(&locale, None))),
                Err(error) => {
                    let outcome = match error {
                        transport::LayoutDeleteFailure::InUse => LayoutProblem::InUse,
                        transport::LayoutDeleteFailure::RevisionConflict => LayoutProblem::Conflict,
                        transport::LayoutDeleteFailure::Unconfirmed => {
                            LayoutProblem::DeleteUnconfirmed
                        }
                    };
                    blocked = outcome != LayoutProblem::InUse;
                    problem = Some(outcome);
                }
            }
        } else if input.command == "cancel-delete" {
            // Re-render the submitted draft without touching the saved layout.
        } else if input.command == "save" {
            let available = symbols
                .iter()
                .map(|symbol| symbol.id.as_str())
                .collect::<Vec<_>>();
            if !draft.all_symbols_present(&available) {
                problem = Some(LayoutProblem::MissingSymbol);
            } else {
                match origin.save_key(&input.key, &layouts) {
                    Err(error) => problem = Some(error),
                    Ok(key) => {
                        let address = layout_address(&locale, Some(&key));
                        if current.is_some_and(|layout| draft == saved_slots(layout)) {
                            return native_response(Redirect::to(&address));
                        }
                        let result = transport::save_page_template(
                            Some(session.token),
                            Some(session.tenant),
                            key,
                            locale.clone(),
                            draft.header.clone(),
                            draft.footer.clone(),
                            origin.expected_revision(),
                        )
                        .await;
                        match result {
                            Ok(_) => return native_response(Redirect::to(&address)),
                            Err(transport::LayoutSaveFailure::RevisionConflict)
                                if origin == LayoutOrigin::New =>
                            {
                                problem = Some(LayoutProblem::KeyTaken);
                            }
                            Err(transport::LayoutSaveFailure::RevisionConflict) => {
                                problem = Some(LayoutProblem::Conflict);
                                blocked = true;
                            }
                            Err(transport::LayoutSaveFailure::Unconfirmed) => {
                                // Without an acknowledgement, check the catalog before retrying.
                                problem = Some(LayoutProblem::SaveUnconfirmed);
                                blocked = true;
                            }
                        }
                    }
                }
            }
        } else if let Err(error) = apply_slot_command(&mut draft, &input, &symbols) {
            problem = Some(error);
        }
    }

    let status = problem.map_or(StatusCode::OK, LayoutProblem::status);
    let controls = LayoutControls {
        locale,
        key: input.key,
        origin,
        csrf: input.csrf,
        tenant: input.tenant,
        ui_locale: input.ui_locale,
        draft,
        symbols,
        blocked,
        confirm_delete,
    };
    let messages = i18n::native_form_messages(controls.ui_locale.as_deref());
    let (title, lang) = messages
        .resolve_with_locale("pages.nativeLayout.title")
        .map_or_else(
            || ("Arrange layout sections".to_owned(), "en".to_owned()),
            rustok_ui_i18n::ResolvedMessage::into_parts,
        );
    let reopen_key = match (controls.origin, problem) {
        (LayoutOrigin::Saved(_), Some(LayoutProblem::MissingLayout)) => None,
        (LayoutOrigin::Saved(_), _) => Some(controls.key.clone()),
        (LayoutOrigin::New, Some(LayoutProblem::SaveUnconfirmed | LayoutProblem::KeyTaken)) => {
            validate_template_key(&controls.key).ok()
        }
        (LayoutOrigin::New, _) => None,
    };
    let reopen = if reopen_key.is_some() {
        messages.t("pages.nativeLayout.reopen", "Open the saved layout")
    } else {
        messages.t("pages.nativeLayout.browse", "Show layouts")
    };
    let address = layout_address(&controls.locale, reopen_key.as_deref());
    let html = Owner::new().with(move || {
        view! {
        <html lang=lang>
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <meta name="referrer" content="no-referrer" />
                <title>{title.clone()}</title>
            </head>
            <body>
                <main>
                    <h1>{title}</h1>
                    <NativeLayoutControls controls problem />
                    <p><a href=address target="_blank" rel="noopener noreferrer">{reopen}</a></p>
                </main>
            </body>
        </html>
    }.to_html()
    });
    native_response((status, Html(format!("<!doctype html>{html}"))))
}

struct LayoutControls {
    locale: String,
    key: String,
    origin: LayoutOrigin,
    csrf: String,
    tenant: String,
    ui_locale: Option<String>,
    draft: LayoutSlots,
    symbols: Vec<CatalogSymbol>,
    blocked: bool,
    confirm_delete: bool,
}

#[component]
fn NativeLayoutControls(controls: LayoutControls, problem: Option<LayoutProblem>) -> impl IntoView {
    let label = |key, fallback| i18n::t(controls.ui_locale.as_deref(), key, fallback);
    let available = controls
        .symbols
        .iter()
        .map(|symbol| symbol.id.as_str())
        .collect::<Vec<_>>();
    let missing = !controls.draft.all_symbols_present(&available);
    let notice = problem
        .or(missing.then_some(LayoutProblem::MissingSymbol))
        .map(|problem| problem.copy(controls.ui_locale.as_deref()));
    let creating = controls.origin == LayoutOrigin::New;
    let heading = if creating {
        format!(
            "{} · {}",
            label("pages.nativeLayout.new", "New layout"),
            controls.locale
        )
    } else {
        format!("{} · {}", controls.key, controls.locale)
    };
    let content = label("pages.layoutEditor.content", "Page content (fixed)");
    let preview = label("pages.layoutEditor.previewDraft", "Preview unsaved layout");
    let save = if creating {
        label("pages.nativeLayout.create", "Create layout")
    } else {
        label("pages.nativeLayout.save", "Save layout")
    };
    let key_label = label("pages.layoutUsage.key", "Layout key");
    let key_hint = LayoutProblem::InvalidKey.copy(controls.ui_locale.as_deref());
    let key_invalid = matches!(
        problem,
        Some(LayoutProblem::InvalidKey | LayoutProblem::KeyTaken)
    );
    let help = label(
        "pages.nativeLayout.help",
        "Add, remove or move sections. Nothing is written until you save; published pages do not change automatically.",
    );
    let preview_href = (!controls.blocked && !missing && !controls.confirm_delete)
        .then(|| layout_draft_preview_href(&controls.locale, &controls.draft));
    let review_delete = label("pages.nativeLayout.reviewDelete", "Delete layout…");
    let review_copy = label("pages.layoutEditor.reviewCopy", "Save as new layout…");
    let reload_catalog = label(
        "pages.nativeLayout.reloadCatalog",
        "Reload catalog and keep draft",
    );
    let copy_help = label(
        "pages.layoutEditor.createHelp",
        "Choose a new key. Creating a layout does not change existing layouts or page assignments.",
    );
    let confirm = label(
        "pages.nativeLayout.confirmDelete",
        "Permanently delete layout",
    );
    let cancel = label(
        "pages.nativeLayout.cancelDelete",
        "Keep layout and return to draft",
    );
    let delete_help = label(
        "pages.nativeLayout.deleteHelp",
        "This deletes the saved layout in the locale shown above and discards this editor draft. Published pages are not rewritten.",
    );
    let blockers = (!creating)
        .then(|| crate::core::layout_blockers_href(&controls.key, &controls.locale, None));
    let blockers_label = label("pages.layoutBlockers.view", "Find pages blocking deletion");
    let confirmation = controls.confirm_delete;
    let header = slot_controls(LayoutSlot::Header, &controls);
    let footer = slot_controls(LayoutSlot::Footer, &controls);
    view! {
        <h2>{heading}</h2>
        <p>{help}</p>
        {creating.then(|| view! { <p>{copy_help}</p> })}
        {notice.map(|notice| view! { <p role="alert">{notice}</p> })}
        <form method="post" action=NATIVE_LAYOUT_EDIT_PATH class="space-y-3">
            {if creating {
                view! {
                    <label class="flex flex-col gap-1">
                        {key_label}
                        <Input name="key" default_value=controls.key render_value=true
                            invalid=key_invalid described_by="native-layout-key-hint"
                            attr:maxlength=MAX_CREATE_TEMPLATE_KEY_LENGTH.to_string() />
                    </label>
                    <p id="native-layout-key-hint">{key_hint}</p>
                }.into_any()
            } else {
                view! { <Input r#type="hidden" name="key" default_value=controls.key render_value=true /> }.into_any()
            }}
            <Input r#type="hidden" name="locale" default_value=controls.locale render_value=true />
            <Input r#type="hidden" name="revision" default_value=controls.origin.form_value() render_value=true />
            <Input r#type="hidden" name="tenant" default_value=controls.tenant render_value=true />
            <Input r#type="hidden" name="csrf" default_value=controls.csrf render_value=true />
            <Input r#type="hidden" name="ui_locale" default_value=controls.ui_locale.unwrap_or_default() render_value=true />
            <Input r#type="hidden" name="header" default_value=controls.draft.header.join(",") render_value=true />
            <Input r#type="hidden" name="footer" default_value=controls.draft.footer.join(",") render_value=true />
            {if confirmation {
                view! {
                    <fieldset class="space-y-3">
                        <legend>{confirm.clone()}</legend>
                        <p>{delete_help}</p>
                        <Button size=Size::Sm variant=ButtonVariant::Outline r#type="submit" name="command" attr:value="cancel-delete">{cancel}</Button>
                        <Button size=Size::Sm variant=ButtonVariant::Destructive r#type="submit" name="command" attr:value="confirm-delete">{confirm}</Button>
                    </fieldset>
                }.into_any()
            } else {
                view! {
            <fieldset disabled=controls.blocked class="space-y-3">
                {header}
                <p class="rounded border border-dashed p-2 text-center">{content}</p>
                {footer}
                <Button size=Size::Sm r#type="submit" name="command" attr:value="save" disabled=missing>
                    {save}
                </Button>
                {(!creating).then(|| view! {
                    <Button size=Size::Sm variant=ButtonVariant::Outline r#type="submit" name="command" attr:value="review-delete">
                        {review_delete}
                    </Button>
                })}
            </fieldset>
            {(creating && controls.blocked).then(|| view! {
                <Button size=Size::Sm variant=ButtonVariant::Outline r#type="submit" name="command" attr:value=RELOAD_DRAFT_CATALOG_COMMAND>
                    {reload_catalog}
                </Button>
            })}
            {(!creating).then(|| view! {
                <Button size=Size::Sm variant=ButtonVariant::Outline r#type="submit" name="command" attr:value=REVIEW_COPY_COMMAND>
                    {review_copy}
                </Button>
            })}
                }.into_any()
            }}
        </form>
        {blockers.map(|href| view! {
            <p><a class="text-primary underline" href=href target="_blank" rel="noopener noreferrer">{blockers_label}</a></p>
        })}
        {preview_href.map(|href| view! {
            <p><a class="text-primary underline" href=href target="_blank" rel="noopener noreferrer">{preview}</a></p>
        })}
    }
}

fn slot_controls(slot: LayoutSlot, controls: &LayoutControls) -> impl IntoView + use<> {
    let label = |key, fallback| i18n::t(controls.ui_locale.as_deref(), key, fallback);
    let (slot_name, picker, title) = match slot {
        LayoutSlot::Header => (
            "header",
            "pick_header",
            label("pages.layoutEditor.header", "Header"),
        ),
        LayoutSlot::Footer => (
            "footer",
            "pick_footer",
            label("pages.layoutEditor.footer", "Footer"),
        ),
    };
    let up = label("pages.layoutEditor.up", "Move up");
    let down = label("pages.layoutEditor.down", "Move down");
    let remove = label("pages.layoutEditor.remove", "Remove");
    let add = label("pages.layoutEditor.add", "Add");
    let choose = label("pages.layoutEditor.choose", "Choose a symbol");
    let empty = label("pages.layoutEditor.empty", "No symbols in this section.");
    let unknown = label(
        "pages.layoutEditor.notInCatalog",
        "Unavailable in this locale",
    );
    let ids = controls.draft.ids(slot);
    let rows = ids.iter().enumerate().map(|(index, id)| {
        let name = controls.symbols.iter().find(|symbol| symbol.id == *id)
            .map_or_else(|| format!("{id} ({unknown})"), |symbol| symbol.name.clone());
        let up_command = format!("up:{slot_name}:{id}");
        let down_command = format!("down:{slot_name}:{id}");
        let remove_command = format!("remove:{slot_name}:{id}");
        let remove_label = remove.clone();
        view! {
            <li class="flex flex-wrap items-center gap-2">
                <span title=id.clone()>{name.clone()}</span>
                <Button name="command" size=Size::Xs variant=ButtonVariant::Outline r#type="submit"
                    attr:value=up_command disabled=index == 0 aria_label=format!("{up}: {name}")>"↑"</Button>
                <Button name="command" size=Size::Xs variant=ButtonVariant::Outline r#type="submit"
                    attr:value=down_command disabled=index + 1 == ids.len() aria_label=format!("{down}: {name}")>"↓"</Button>
                <Button name="command" size=Size::Xs variant=ButtonVariant::Outline r#type="submit"
                    attr:value=remove_command aria_label=format!("{remove}: {name}")>{remove_label}</Button>
            </li>
        }
    }).collect_view();
    let options = controls
        .symbols
        .iter()
        .filter(|symbol| !controls.draft.contains(&symbol.id))
        .map(|symbol| SelectOption {
            value: symbol.id.clone(),
            label: symbol.name.clone(),
            disabled: false,
        })
        .collect::<Vec<_>>();
    let can_add = controls.draft.has_capacity(slot) && !options.is_empty();
    let add_command = format!("add:{slot_name}");
    view! {
        <fieldset class="rounded border border-border p-3">
            <legend>{title}</legend>
            {ids.is_empty().then(|| view! { <p>{empty}</p> })}
            <ol class="list-decimal space-y-2 pl-5">{rows}</ol>
            <div class="flex flex-wrap gap-2">
                <Select name=picker options=Signal::derive(move || options.clone()) size=Size::Sm
                    placeholder=choose.clone() aria_label=choose disabled=!can_add />
                <Button name="command" size=Size::Sm variant=ButtonVariant::Outline r#type="submit"
                    attr:value=add_command disabled=!can_add>{add}</Button>
            </div>
        </fieldset>
    }
}

#[component]
pub(crate) fn NativeSiteLayoutEditor(default_locale: String) -> impl IntoView {
    if use_context::<NativeLayoutEditorMounted>().is_none() {
        return ().into_any();
    }
    let Some(session) =
        use_context::<ServerAuthSnapshot>().and_then(|auth| verified_manager(auth).ok())
    else {
        return ().into_any();
    };
    let Some(secret) = crate::csrf_secret_from_access_token(&session.token) else {
        return ().into_any();
    };

    let csrf = StoredValue::new(crate::derive_csrf_token(&secret));
    let tenant = StoredValue::new(session.tenant.clone());
    let session = StoredValue::new(session);
    let default_locale = StoredValue::new(default_locale);
    let locale = use_route_query_value(LOCALE_QUERY);
    let key = use_route_query_value(KEY_QUERY);
    let new = use_route_query_value(NEW_QUERY);
    let creating = move || new.get().as_deref() == Some("true") && key.get().is_none();
    let ui_locale = StoredValue::new(use_context::<UiRouteContext>().unwrap_or_default().locale);
    let title = i18n::t(
        ui_locale.get_value().as_deref(),
        "pages.nativeLayout.title",
        "Arrange layout sections",
    );
    let locale_label = i18n::t(
        ui_locale.get_value().as_deref(),
        "pages.symbolUsage.locale",
        "Document locale",
    );
    let browse = i18n::t(
        ui_locale.get_value().as_deref(),
        "pages.nativeLayout.browse",
        "Show layouts",
    );
    let empty = StoredValue::new(i18n::t(
        ui_locale.get_value().as_deref(),
        "pages.nativeLayout.empty",
        "No custom layouts in this locale.",
    ));
    let new_label = StoredValue::new(i18n::t(
        ui_locale.get_value().as_deref(),
        "pages.nativeLayout.new",
        "New layout",
    ));
    let data = Resource::new(
        move || (locale.get(), key.get().is_some() || creating()),
        move |(requested, include_symbols)| async move {
            let Some(requested) = requested else {
                return Ok(None);
            };
            let locale = locale_key(&requested)
                .ok_or_else(|| LayoutProblem::Invalid.copy(ui_locale.get_value().as_deref()))?;
            load_editor_data(&session.get_value(), &locale, include_symbols)
                .await
                .map(|data| Some((locale, data)))
                .map_err(|error| error.copy(ui_locale.get_value().as_deref()))
        },
    );

    view! {
        <details id=ANCHOR class="space-y-3 rounded-xl border border-border bg-card p-4" open=move || locale.get().is_some()>
            <summary class="cursor-pointer font-semibold">{title}</summary>
            <form method="get" class="flex flex-wrap items-end gap-3">
                <label class="flex flex-col gap-1">
                    {locale_label}
                    <Input name=LOCALE_QUERY default_value=locale.get_untracked().unwrap_or_else(|| default_locale.get_value())
                        required=true render_value=true />
                </label>
                <Button size=Size::Sm variant=ButtonVariant::Outline r#type="submit">{browse}</Button>
            </form>
            <Suspense fallback=|| ()>
                {move || data.get().map(|result| match result {
                    Ok(Some((locale, data))) => {
                        let selected_key = key.get();
                        let selected = data.layouts.iter().find(|layout| selected_key.as_deref() == Some(layout.key.as_str()));
                        let links = data.layouts.iter().map(|layout| {
                            let href = layout_address(&locale, Some(layout.key.as_str()));
                            let active = (selected_key.as_deref() == Some(layout.key.as_str())).then_some("true");
                            view! { <li><a class="text-primary underline" href=href rel="external" aria-current=active>{layout.key.clone()}</a></li> }
                        }).collect_view();
                        let problem = (selected_key.is_some() && selected.is_none())
                            .then(|| LayoutProblem::MissingLayout.copy(ui_locale.get_value().as_deref()));
                        let creating = creating();
                        let new_href = (!creating).then(|| new_layout_address(&locale));
                        let origin = if creating {
                            Some((String::new(), LayoutOrigin::New, LayoutSlots::default()))
                        } else {
                            selected.and_then(|layout| LayoutOrigin::parse(&layout.revision).map(|origin| (layout.key.clone(), origin, saved_slots(layout))))
                        };
                        let editor = origin.map(|(key, origin, draft)| {
                            let controls = LayoutControls {
                                locale, key, origin, csrf: csrf.get_value(), tenant: tenant.get_value(),
                                ui_locale: ui_locale.get_value(), draft, symbols: data.symbols, blocked: false, confirm_delete: false,
                            };
                            view! { <NativeLayoutControls controls problem=None /> }
                        });
                        view! {
                            {problem.map(|problem| view! { <p role="alert">{problem}</p> })}
                            {data.layouts.is_empty().then(|| view! { <p>{empty.get_value()}</p> })}
                            <ul class="flex flex-wrap gap-3">{links}</ul>
                            {new_href.map(|href| view! {
                                <p><a class="text-primary underline" href=href rel="external">{new_label.get_value()}</a></p>
                            })}
                            {editor}
                        }.into_any()
                    }
                    Ok(None) => ().into_any(),
                    Err(error) => view! { <p role="alert">{error}</p> }.into_any(),
                })}
            </Suspense>
        </details>
    }.into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED_REVISION: &str = "876f2812-5513-4f91-a161-4f7d8fed63f6";

    fn form(command: &str) -> NativeLayoutForm {
        NativeLayoutForm {
            tenant: "site".into(),
            csrf: String::new(),
            locale: "fr-CA".into(),
            key: "Article:Main".into(),
            revision: SAVED_REVISION.into(),
            header: "Site:Header,nav".into(),
            footer: String::new(),
            ui_locale: Some("en".into()),
            pick_header: None,
            pick_footer: Some("Legal:EU".into()),
            command: command.into(),
        }
    }

    #[test]
    fn new_layout_submits_create_only_and_preserves_case_of_existing_keys() {
        let saved = PageTemplateSummary {
            key: "article".into(),
            locale: "fr-CA".into(),
            header_symbol_ids: vec!["Site:Header".into()],
            footer_symbol_ids: vec![],
            revision: SAVED_REVISION.into(),
        };
        let layouts = [saved];
        let new = LayoutOrigin::parse("new").unwrap();
        assert_eq!(new.expected_revision(), None);
        assert_eq!(
            new.save_key(" Spring_Landing ", &layouts),
            Ok("spring_landing".into())
        );
        assert_eq!(
            new.save_key("ARTICLE", &layouts),
            Err(LayoutProblem::KeyTaken)
        );
        assert_eq!(
            new.save_key("Default", &layouts),
            Err(LayoutProblem::InvalidKey)
        );
        assert_eq!(
            new.save_key("bad/key", &layouts),
            Err(LayoutProblem::InvalidKey)
        );
        assert_eq!(new.save_key("", &layouts), Err(LayoutProblem::InvalidKey));

        let edit = LayoutOrigin::parse(SAVED_REVISION).unwrap();
        assert_eq!(edit.expected_revision().as_deref(), Some(SAVED_REVISION));
        assert_eq!(
            edit.save_key("Article:Main", &layouts),
            Ok("Article:Main".into())
        );
        assert!(LayoutOrigin::parse("").is_none());
        assert!(LayoutOrigin::parse("0").is_none());
        assert!(LayoutOrigin::parse("00000000-0000-0000-0000-000000000000").is_none());
        assert!(LayoutOrigin::parse("-1").is_none());
    }

    #[test]
    fn copying_a_submitted_draft_discards_the_source_identity_not_the_slots_or_scope() {
        let mut input = form(REVIEW_COPY_COMMAND);
        input.footer = "Legal:EU".into();
        let source = LayoutOrigin::parse(&input.revision).unwrap();

        // No catalog row or current revision is needed to prepare the new draft.
        let copy = begin_layout_copy(&mut input, source).unwrap();
        assert_eq!(copy.expected_revision(), None);
        assert!(input.key.is_empty());
        assert_eq!(input.locale, "fr-CA");
        let draft = form_slots(&input.header, &input.footer).unwrap();
        assert_eq!(draft.header, ["Site:Header", "nav"]);
        assert_eq!(draft.footer, ["Legal:EU"]);
        assert_eq!(copy.save_key("my-copy", &[]), Ok("my-copy".into()));
        assert!(begin_layout_copy(&mut input, LayoutOrigin::New).is_none());
    }

    #[test]
    fn create_form_keeps_the_key_editable_and_the_draft_after_a_collision() {
        let input = form("save");
        let html = Owner::new().with(|| {
            let controls = LayoutControls {
                draft: form_slots(&input.header, &input.footer).unwrap(),
                locale: input.locale,
                key: "article".into(),
                origin: LayoutOrigin::New,
                csrf: input.csrf,
                tenant: input.tenant,
                ui_locale: input.ui_locale,
                symbols: ["Site:Header", "nav"]
                    .into_iter()
                    .map(|id| CatalogSymbol {
                        id: id.into(),
                        name: id.into(),
                    })
                    .collect(),
                blocked: false,
                confirm_delete: false,
            };
            view! { <NativeLayoutControls controls problem=Some(LayoutProblem::KeyTaken) /> }
                .to_html()
        });
        let (key, _) = html.split_once("name=\"key\"").unwrap();
        assert!(
            key.rsplit_once(concat!("<", "input"))
                .unwrap()
                .1
                .contains("type=\"text\"")
        );
        assert!(html.contains("value=\"article\""));
        assert!(html.contains("value=\"new\""));
        assert!(html.contains("value=\"remove:header:Site:Header\""));
        assert!(html.contains("Create layout"));
        assert!(!html.contains("value=\"review-delete\""));
        assert!(html.contains("Choose another key"));
        assert!(!html.contains(concat!("<", "fieldset disabled")));
    }

    #[test]
    fn native_commands_preserve_case_and_order_and_reject_duplicate_symbols() {
        let symbols = [CatalogSymbol {
            id: "Legal:EU".into(),
            name: "Legal links".into(),
        }];
        let mut input = form("down:header:Site:Header");
        let mut draft = form_slots(&input.header, &input.footer).unwrap();
        apply_slot_command(&mut draft, &input, &symbols).unwrap();
        assert_eq!(draft.header, ["nav", "Site:Header"]);
        input.command = "up:header:site:header".into();
        assert_eq!(
            apply_slot_command(&mut draft, &input, &symbols),
            Err(LayoutProblem::Invalid)
        );
        input.command = "add:footer".into();
        apply_slot_command(&mut draft, &input, &symbols).unwrap();
        assert_eq!(draft.footer, ["Legal:EU"]);
        assert_eq!(
            apply_slot_command(&mut draft, &input, &symbols),
            Err(LayoutProblem::Invalid)
        );
        input.command = "remove:header:Site:Header".into();
        apply_slot_command(&mut draft, &input, &symbols).unwrap();
        assert_eq!(draft.header, ["nav"]);
        assert!(form_slots("Legal:EU", "Legal:EU").is_none());
        assert!(form_slots("Site:Header,", "").is_none());
    }

    #[test]
    fn longest_valid_composition_fits_the_preview_query_limit() {
        let ids = (0..LAYOUT_EDITOR_SLOT_CAPACITY * 2)
            .map(|index| {
                format!(
                    "{index:02}{}",
                    ":".repeat(fly::MAXIMUM_IDENTIFIER_LENGTH - 2)
                )
            })
            .collect::<Vec<_>>();
        let header = ids[..LAYOUT_EDITOR_SLOT_CAPACITY].join(",");
        let footer = ids[LAYOUT_EDITOR_SLOT_CAPACITY..].join(",");
        let draft = form_slots(&header, &footer).unwrap();
        let href = layout_draft_preview_href("fr-CA", &draft);
        let query = href.split_once('?').unwrap().1;
        assert!(query.len() < 8192);
        assert!(query.contains(&format!("header={header}&footer={footer}")));
        assert!(!draft.clone().add(LayoutSlot::Header, "extra".into()));
    }

    #[test]
    fn draft_form_renders_native_submitters_and_disables_saving_on_a_conflict() {
        let input = form("save");
        let html = Owner::new().with(|| {
            let controls = LayoutControls {
                draft: form_slots(&input.header, &input.footer).unwrap(),
                locale: input.locale,
                key: input.key,
                origin: LayoutOrigin::parse(&input.revision).unwrap(),
                csrf: input.csrf,
                tenant: input.tenant,
                ui_locale: input.ui_locale,
                symbols: vec![],
                blocked: true,
                confirm_delete: false,
            };
            view! { <NativeLayoutControls controls problem=Some(LayoutProblem::Conflict) /> }
                .to_html()
        });
        assert!(html.contains(&format!("action=\"{NATIVE_LAYOUT_EDIT_PATH}\"")));
        assert!(html.contains("name=\"revision\""));
        assert!(html.contains("value=\"remove:header:Site:Header\""));
        assert!(html.contains("value=\"save\""));
        let disabled = html.find(concat!("<", "fieldset disabled")).unwrap();
        let end = html.rfind("</fieldset>").unwrap();
        let copy = html.find("value=\"review-copy\"").unwrap();
        assert!(disabled < end && end < copy);
        assert!(!html.contains(crate::core::LAYOUT_DRAFT_PREVIEW_PATH));
    }

    #[test]
    fn deletion_confirmation_identifies_the_exact_layout_and_preserves_the_draft_on_cancel() {
        let input = form("review-delete");
        let html = Owner::new().with(|| {
            let controls = LayoutControls {
                draft: form_slots(&input.header, &input.footer).unwrap(),
                locale: input.locale,
                key: input.key,
                origin: LayoutOrigin::parse(&input.revision).unwrap(),
                csrf: input.csrf,
                tenant: input.tenant,
                ui_locale: input.ui_locale,
                symbols: vec![],
                blocked: false,
                confirm_delete: true,
            };
            view! { <NativeLayoutControls controls problem=None /> }.to_html()
        });
        assert!(html.contains("Article:Main · fr-CA"));
        assert!(html.contains(SAVED_REVISION));
        assert!(html.contains("value=\"Site:Header,nav\""));
        let cancel = html.find("value=\"cancel-delete\"").unwrap();
        let confirm = html.find("value=\"confirm-delete\"").unwrap();
        assert!(cancel < confirm);
        assert!(!html.contains("value=\"save\""));
    }

    #[test]
    fn native_layout_editor_can_mount_as_a_bounded_form_handler() {
        drop(axum::Router::<()>::new().route(
            NATIVE_LAYOUT_EDIT_PATH,
            axum::routing::post(edit_native_layout).layer(axum::extract::DefaultBodyLimit::max(
                NATIVE_LAYOUT_FORM_LIMIT,
            )),
        ));
    }

    #[tokio::test]
    async fn anonymous_layout_form_is_denied_before_the_catalog_is_read() {
        let response =
            edit_native_layout(Extension(ServerAuthSnapshot::default()), Form(form("save"))).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }
}
