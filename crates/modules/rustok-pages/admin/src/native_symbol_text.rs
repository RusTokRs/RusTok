//! Native (non-hydrated) editor for plain text leaves of a saved site symbol.

use axum::{
    Extension, Form,
    http::{StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use leptos::prelude::*;
use leptos_ui_routing::use_route_query_value;
use rustok_auth_ui::ui::leptos::ServerAuthSnapshot;
use rustok_ui_core::{UiCspNonce, UiRouteContext, encode_ui_query_pairs};
use rustok_ui_leptos::{Button, Input, Size, Textarea};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

use crate::{
    effective_permissions_grant, i18n::t, model::SiteSymbolSummary,
    symbol_workspace::SymbolWorkspace, transport,
};

pub const NATIVE_SYMBOL_TEXT_SAVE_PATH: &str = "/api/admin/pages/symbol/text";
pub const NATIVE_SYMBOL_TEXT_PREVIEW_PATH: &str = "/api/admin/pages/symbol/text/preview";
// Browsers submit line feeds as CRLF, and each byte can take three URL-encoded characters.
pub const NATIVE_SYMBOL_TEXT_FORM_LIMIT: usize = 64 * 1024;
const MAX_TEXT_BYTES: usize = 8 * 1024;
const SYMBOL_KEY: &str = "pages_symbol_text_id";
const LOCALE_KEY: &str = "pages_symbol_text_locale";
const LAYER_KEY: &str = "pages_symbol_text_layer";
const REVISION_CONFLICT: &str = "PAGE_SITE_SYMBOL_REVISION_CONFLICT";

/// Only provide on the SSR host that registers the POST handler.
#[derive(Clone, Copy)]
pub struct NativeSymbolTextEditorMounted;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSymbolTextForm {
    symbol_id: String,
    locale: String,
    layer: String,
    revision: String,
    csrf: String,
    text: String,
}

fn editor_address(locale: &str, symbol: Option<&str>, layer: Option<&str>) -> String {
    let mut pairs = vec![(LOCALE_KEY, locale)];
    if let Some(symbol) = symbol {
        pairs.push((SYMBOL_KEY, symbol));
    }
    if let Some(layer) = layer {
        pairs.push((LAYER_KEY, layer));
    }
    let base = UiRouteContext::default().admin_module_route_base("pages");
    format!(
        "{base}?{}#site-symbol-text-editor",
        encode_ui_query_pairs(&pairs)
    )
}

fn locale_key(locale: &str) -> Option<String> {
    rustok_api::TenantLocale::new(locale)
        .ok()
        .map(rustok_api::TenantLocale::into_inner)
}

fn normalize_native_text(text: &str) -> Option<Cow<'_, str>> {
    if text.contains('\0') {
        return None;
    }
    let text = if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    };
    (text.len() <= MAX_TEXT_BYTES).then_some(text)
}

fn editable_text(component: &fly::ComponentObject) -> Option<Cow<'_, str>> {
    if !matches!(component.component_type(), "text" | "heading")
        || component.symbol_id.is_some()
        || component.provider.is_some()
        || !matches!(&component.components, fly::ComponentChildren::Nodes(children) if children.is_empty())
    {
        return None;
    }
    normalize_native_text(component.extensions.get("content")?.as_str()?)
}

fn patch_text(
    workspace: &SymbolWorkspace,
    layer: &str,
    text: &str,
) -> Result<Option<fly::ProjectDocument>, String> {
    let document = workspace.document();
    let existing = document
        .component(layer)
        .and_then(editable_text)
        .ok_or("This layer is not an editable plain-text leaf")?;
    if text == existing.as_ref() {
        return Ok(None);
    }
    let mut editor = fly::FlyEditor::new(document, fly::RegistrySet::with_builtins());
    editor
        .apply(fly::EditorCommand::Patch {
            component_id: layer.to_owned(),
            patch: fly::ComponentPatch::default()
                .set_field("content", serde_json::Value::String(text.to_owned())),
        })
        .map_err(|error| error.to_string())?;
    Ok(Some(editor.document().clone()))
}

fn no_store(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

struct PreparedTextEdit {
    token: String,
    tenant: String,
    symbol: SiteSymbolSummary,
    layer: String,
    workspace: SymbolWorkspace,
    edited: Option<fly::ProjectDocument>,
}

async fn prepare_text_edit(
    auth: ServerAuthSnapshot,
    input: NativeSymbolTextForm,
) -> Result<PreparedTextEdit, Response> {
    let (Some(session), Some(user)) = (auth.session, auth.user) else {
        return Err(no_store((
            StatusCode::UNAUTHORIZED,
            "A verified admin session is required.",
        )));
    };
    if user.email_verification_required
        || !effective_permissions_grant(&user.permissions, "pages:manage")
        || !crate::csrf_secret_from_access_token(&session.token)
            .is_some_and(|secret| crate::verify_csrf_token(&secret, &input.csrf))
    {
        return Err(no_store((
            StatusCode::FORBIDDEN,
            "The session cannot edit site symbols. Reopen the editor.",
        )));
    }
    let Some(locale) = locale_key(&input.locale) else {
        return Err(no_store((
            StatusCode::BAD_REQUEST,
            "Invalid symbol locale.",
        )));
    };
    let invalid_edit = || no_store((StatusCode::BAD_REQUEST, "Invalid symbol text edit."));
    if fly::validate_identifier(&input.symbol_id).is_err()
        || fly::validate_identifier(&input.layer).is_err()
        || input.revision.len() != 64
        || !input.revision.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(invalid_edit());
    }
    let text = normalize_native_text(&input.text).ok_or_else(invalid_edit)?;
    let catalog = transport::fetch_site_symbols(
        Some(session.token.clone()),
        Some(session.tenant.clone()),
        locale.clone(),
    )
    .await
    .map_err(|_| {
        no_store((
            StatusCode::BAD_GATEWAY,
            "The symbol catalog could not be loaded.",
        ))
    })?;
    let symbol = catalog
        .iter()
        .find(|symbol| symbol.symbol_id == input.symbol_id && symbol.locale == locale)
        .filter(|symbol| symbol.revision == input.revision)
        .ok_or_else(revision_conflict)?;
    let unprocessable = |error| no_store((StatusCode::UNPROCESSABLE_ENTITY, error));
    let workspace = SymbolWorkspace::open(&symbol.symbol_id, &symbol.content_json, &catalog)
        .map_err(unprocessable)?;
    let edited = patch_text(&workspace, &input.layer, &text).map_err(unprocessable)?;
    Ok(PreparedTextEdit {
        token: session.token,
        tenant: session.tenant,
        symbol: symbol.clone(),
        layer: input.layer,
        workspace,
        edited,
    })
}

fn revision_conflict() -> Response {
    no_store((
        StatusCode::CONFLICT,
        "The site symbol changed or was removed. Copy your text before reopening the editor.",
    ))
}

pub async fn save_native_symbol_text(
    Extension(auth): Extension<ServerAuthSnapshot>,
    Form(input): Form<NativeSymbolTextForm>,
) -> Response {
    let edit = match prepare_text_edit(auth, input).await {
        Ok(edit) => edit,
        Err(response) => return response,
    };
    let symbol = edit.symbol;
    let address = editor_address(&symbol.locale, Some(&symbol.symbol_id), Some(&edit.layer));
    let Some(document) = edit.edited else {
        return no_store(Redirect::to(&address));
    };
    let content = match edit.workspace.encode(&document) {
        Ok(content) => content,
        Err(error) => return no_store((StatusCode::UNPROCESSABLE_ENTITY, error)),
    };
    match transport::save_site_symbol(
        Some(edit.token),
        Some(edit.tenant),
        symbol.symbol_id,
        symbol.locale,
        symbol.name,
        content,
        Some(symbol.revision),
    )
    .await
    {
        Ok(_) => no_store(Redirect::to(&address)),
        Err(error)
            if error
                .extensions
                .as_ref()
                .and_then(|info| info.code.as_deref())
                == Some(REVISION_CONFLICT) =>
        {
            revision_conflict()
        }
        Err(error) if matches!(error.error, rustok_graphql::GraphqlHttpError::Graphql(_)) => {
            no_store((
                StatusCode::UNPROCESSABLE_ENTITY,
                "Pages rejected the text edit. The symbol was not changed.",
            ))
        }
        Err(_) => no_store((
            StatusCode::BAD_GATEWAY,
            "Could not confirm the save. Reopen the editor before retrying.",
        )),
    }
}

/// This form destination only reads the catalog and renders a temporary Fly document.
pub async fn preview_native_symbol_text(
    Extension(auth): Extension<ServerAuthSnapshot>,
    Form(input): Form<NativeSymbolTextForm>,
) -> Response {
    let edit = match prepare_text_edit(auth, input).await {
        Ok(edit) => edit,
        Err(response) => return response,
    };
    let document = edit.edited.unwrap_or_else(|| edit.workspace.document());
    native_symbol_text_preview_response(&document)
}

fn native_symbol_text_preview_response(document: &fly::ProjectDocument) -> Response {
    let html = match fly_leptos::render_section_preview_document(document) {
        Ok(html) => html,
        Err(error) => return no_store((StatusCode::UNPROCESSABLE_ENTITY, error.to_string())),
    };
    match crate::pages_server_preview_response(&html) {
        Ok(mut response) => {
            response.headers_mut().append(
                header::CONTENT_SECURITY_POLICY,
                header::HeaderValue::from_static(
                    "sandbox; form-action 'none'; frame-ancestors 'none'",
                ),
            );
            response
        }
        Err(error) => no_store((StatusCode::INTERNAL_SERVER_ERROR, error.to_string())),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SymbolEditView {
    revision: String,
    layers: Vec<(String, String)>,
    preview: Result<String, String>,
}

fn symbol_view(
    symbol: &SiteSymbolSummary,
    catalog: &[SiteSymbolSummary],
    nonce: Option<&str>,
) -> Result<SymbolEditView, String> {
    let workspace = SymbolWorkspace::open(&symbol.symbol_id, &symbol.content_json, catalog)?;
    let document = workspace.document();
    let mut layers = Vec::new();
    document.project().visit_components(|component, _, _| {
        if let (Some(id), Some(text)) = (component.id(), editable_text(component)) {
            layers.push((id.to_owned(), text.into_owned()));
        }
    });
    let preview =
        fly_leptos::render_section_preview(&document, nonce).map_err(|error| error.to_string());
    Ok(SymbolEditView {
        revision: symbol.revision.clone(),
        layers,
        preview,
    })
}

#[component]
pub(crate) fn NativeSiteSymbolTextEditor(default_locale: String) -> impl IntoView {
    if use_context::<NativeSymbolTextEditorMounted>().is_none() {
        return ().into_any();
    }
    let Some(ServerAuthSnapshot {
        session: Some(session),
        user: Some(user),
    }) = use_context::<ServerAuthSnapshot>()
    else {
        return ().into_any();
    };
    if user.email_verification_required
        || !effective_permissions_grant(&user.permissions, "pages:manage")
    {
        return ().into_any();
    }
    let Some(secret) = crate::csrf_secret_from_access_token(&session.token) else {
        return ().into_any();
    };

    let csrf = StoredValue::new(crate::derive_csrf_token(&secret));
    let nonce =
        StoredValue::new(use_context::<UiCspNonce>().map(|nonce| nonce.as_str().to_owned()));
    let route = use_context::<UiRouteContext>().unwrap_or_default();
    let label = |key, fallback| StoredValue::new(t(route.locale.as_deref(), key, fallback));
    let title = label("pages.nativeSymbol.title", "Edit shared section text");
    let help = label(
        "pages.nativeSymbol.help",
        "Open a symbol, choose a text layer and save. Published pages do not change automatically.",
    );
    let locale_label = label("pages.nativeSymbol.locale", "Document locale");
    let browse = label("pages.nativeSymbol.browse", "Show symbols");
    let empty = label(
        "pages.nativeSymbol.empty",
        "This locale has no site symbols.",
    );
    let layers_empty = label(
        "pages.nativeSymbol.layersEmpty",
        "No editable plain-text layer is selected.",
    );
    let text_label = label("pages.nativeSymbol.text", "Layer text");
    let line_breaks = label(
        "pages.nativeSymbol.lineBreaks",
        "Line breaks are saved in the text. How they display depends on the layer's style.",
    );
    let save = label("pages.nativeSymbol.save", "Save text");
    let preview_unsaved = label(
        "pages.nativeSymbol.previewUnsaved",
        "Preview without saving (new tab)",
    );
    let preview_label = label("pages.nativeSymbol.preview", "Section preview");
    let symbol = use_route_query_value(SYMBOL_KEY);
    let locale = use_route_query_value(LOCALE_KEY);
    let layer = use_route_query_value(LAYER_KEY);
    let fallback = StoredValue::new(default_locale);
    let session = StoredValue::new(session);
    let resource = Resource::new(
        move || (locale.get(), symbol.get()),
        move |(locale, symbol)| async move {
            let Some(locale) = locale else {
                return Ok(None);
            };
            let locale = locale_key(&locale).ok_or("Invalid symbol locale")?;
            let auth = session.get_value();
            let catalog =
                transport::fetch_site_symbols(Some(auth.token), Some(auth.tenant), locale.clone())
                    .await
                    .map_err(|error| error.to_string())?;
            let edit = symbol
                .map(|id| {
                    let found = catalog
                        .iter()
                        .find(|item| item.symbol_id == id && item.locale == locale)
                        .ok_or("Site symbol not found in this locale")?;
                    symbol_view(found, &catalog, nonce.get_value().as_deref())
                        .map(|view| (id, view))
                })
                .transpose()?;
            let links = catalog
                .into_iter()
                .map(|symbol| (symbol.symbol_id, symbol.name))
                .collect::<Vec<_>>();
            Ok::<_, String>(Some((locale, links, edit)))
        },
    );

    view! {
        <details id="site-symbol-text-editor" class="space-y-3 rounded-xl border border-border bg-card p-4" open=move || locale.get().is_some()>
            <summary class="cursor-pointer font-semibold">{title.get_value()}</summary>
            <p class="text-sm text-muted-foreground">{help.get_value()}</p>
            <form method="get" class="flex flex-wrap items-end gap-3">
                <label class="flex flex-col gap-1">
                    {locale_label.get_value()}
                    <Input name=LOCALE_KEY default_value=locale.get_untracked().unwrap_or_else(|| fallback.get_value()) required=true render_value=true />
                </label>
                <Button r#type="submit" size=Size::Sm>{browse.get_value()}</Button>
            </form>
            <Suspense fallback=|| ()>
                {move || resource.get().map(|result| match result {
                    Ok(Some((locale, links, edit))) => {
                        let list = if links.is_empty() {
                            view! { <p>{empty.get_value()}</p> }.into_any()
                        } else {
                            view! { <ul class="flex flex-wrap gap-3">{links.into_iter().map(|(id, name)| {
                                let address = editor_address(&locale, Some(&id), None);
                                let label = name.unwrap_or(id);
                                view! { <li><a class="text-primary underline" href=address rel="external">{label}</a></li> }
                            }).collect_view()}</ul> }.into_any()
                        };
                        let workspace = edit.map(|(symbol_id, edit)| {
                            let selected = match layer.get() {
                                Some(id) => edit.layers.iter().find(|(target, _)| target == &id).cloned(),
                                None => edit.layers.first().cloned(),
                            };
                            let selected_id = selected.as_ref().map(|(id, _)| id.clone());
                            view! {
                                <section class="space-y-3 border-t border-border pt-3">
                                    <h3 class="font-semibold">{symbol_id.clone()}</h3>
                                    {match edit.preview {
                                        Ok(html) => {
                                            view! { <iframe class="block min-h-48 w-full rounded border" title=preview_label.get_value() sandbox="" inert=true tabindex="-1" referrerpolicy="no-referrer" srcdoc=html /> }.into_any()
                                        }
                                        Err(error) => view! { <p role="alert">{error}</p> }.into_any(),
                                    }}
                                    <ul class="flex flex-wrap gap-3">{edit.layers.into_iter().map(|(id, text)| {
                                        let address = editor_address(&locale, Some(&symbol_id), Some(&id));
                                        let active = (selected_id.as_deref() == Some(id.as_str())).then_some("true");
                                        let short: String = text.trim().chars().take(48).collect();
                                        let name = if short.is_empty() {
                                            id.clone()
                                        } else if short.len() < text.trim().len() {
                                            format!("{short}…")
                                        } else {
                                            short
                                        };
                                        view! { <li><a class="text-primary underline" href=address rel="external" title=id aria-current=active>{name}</a></li> }
                                    }).collect_view()}</ul>
                                    {match selected {
                                        Some((layer, text)) => view! {
                                            <form method="post" action=NATIVE_SYMBOL_TEXT_SAVE_PATH class="flex flex-wrap items-end gap-3" {.. leptos::attr::rel("noopener")}>
                                                <Input r#type="hidden" name="symbol_id" default_value=symbol_id render_value=true />
                                                <Input r#type="hidden" name="locale" default_value=locale render_value=true />
                                                <Input r#type="hidden" name="layer" default_value=layer render_value=true />
                                                <Input r#type="hidden" name="revision" default_value=edit.revision render_value=true />
                                                <Input r#type="hidden" name="csrf" default_value=csrf.get_value() render_value=true />
                                                <div class="flex min-w-48 flex-col gap-1">
                                                    <label for="site-symbol-layer-text">{text_label.get_value()}</label>
                                                    <Textarea id="site-symbol-layer-text" name="text" default_value=text render_value=true rows=5 described_by="site-symbol-line-breaks" />
                                                    <p id="site-symbol-line-breaks" class="text-xs text-muted-foreground">{line_breaks.get_value()}</p>
                                                </div>
                                                <Button size=Size::Sm r#type="submit">{save.get_value()}</Button>
                                                <NativeTextPreviewButton label=preview_unsaved.get_value() />
                                            </form>
                                        }.into_any(),
                                        None => view! { <p>{layers_empty.get_value()}</p> }.into_any(),
                                    }}
                                </section>
                            }
                        });
                        view! { {list}{workspace} }.into_any()
                    }
                    Ok(None) => ().into_any(),
                    Err(error) => view! { <p role="alert">{error}</p> }.into_any(),
                })}
            </Suspense>
        </details>
    }.into_any()
}

#[component]
fn NativeTextPreviewButton(label: String) -> impl IntoView {
    view! {
        <Button size=Size::Sm variant=rustok_ui_leptos::ButtonVariant::Outline r#type="submit"
            attr:formaction=NATIVE_SYMBOL_TEXT_PREVIEW_PATH attr:formtarget="_blank">
            {label}
        </Button>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn native_edit_preserves_section_structure_and_changes_only_the_chosen_leaf() {
        let catalog = [];
        let source = json!({
            "components": [
                {"id": "copy", "type": "heading", "content": "Old", "style": {"color": "red"}},
                {"id": "sibling", "type": "text", "content": "Other"},
                {"id": "rich", "type": "text", "content": "Keep", "components": [{"type": "text", "content": "Child"}]}
            ],
            "extra": {"unchanged": true}
        });
        let workspace = SymbolWorkspace::open("header", &source.to_string(), &catalog).unwrap();
        assert!(patch_text(&workspace, "copy", "Old").unwrap().is_none());
        let edited = patch_text(&workspace, "copy", "New").unwrap().unwrap();
        let saved = workspace.encode(&edited).unwrap();
        let symbol: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(symbol["components"][0]["content"], "New");
        assert_eq!(
            symbol["components"][0]["style"],
            source["components"][0]["style"]
        );
        assert_eq!(symbol["components"][1]["content"], "Other");
        assert_eq!(symbol["extra"], source["extra"]);
        assert!(patch_text(&workspace, "rich", "No").is_err());
    }

    #[test]
    fn native_form_keeps_multiple_lines_and_does_not_rewrite_unchanged_legacy_text() {
        let source = json!({"components": [{"id": "copy", "type": "text", "content": "\r\nOld\r\nSecond  "}]});
        let workspace = SymbolWorkspace::open("header", &source.to_string(), &[]).unwrap();
        let same = normalize_native_text("\r\nOld\r\nSecond  ").unwrap();
        assert_eq!(same, "\nOld\nSecond  ");
        assert!(patch_text(&workspace, "copy", &same).unwrap().is_none());

        let new = normalize_native_text("\r\nРаз\rДва\r\n").unwrap();
        let edited = patch_text(&workspace, "copy", &new).unwrap().unwrap();
        let saved = workspace.encode(&edited).unwrap();
        let symbol: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(symbol["components"][0]["content"], "\nРаз\nДва\n");
    }

    #[test]
    fn native_text_limits_apply_after_browser_line_ending_normalization() {
        assert!(normalize_native_text(&"\r\n".repeat(MAX_TEXT_BYTES)).is_some());
        assert!(normalize_native_text(&"я".repeat(MAX_TEXT_BYTES / 2 + 1)).is_none());
        assert!(normalize_native_text("before\0after").is_none());
    }

    #[tokio::test]
    async fn native_preview_uses_the_edit_without_replacing_the_saved_document() {
        let source = json!({"components": [
            {"id": "copy", "type": "text", "content": "Saved heading"},
            {"id": "other", "type": "text", "content": "Unchanged sibling"}
        ]});
        let workspace = SymbolWorkspace::open("header", &source.to_string(), &[]).unwrap();
        let edited = patch_text(&workspace, "copy", "Unsaved heading")
            .unwrap()
            .unwrap();
        let response = native_symbol_text_preview_response(&edited);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let policies = response.headers().get_all(header::CONTENT_SECURITY_POLICY);
        let mut policies = policies.iter();
        assert!(
            policies
                .next()
                .unwrap()
                .to_str()
                .unwrap()
                .contains("style-src 'sha256-")
        );
        assert_eq!(
            policies.next().unwrap(),
            "sandbox; form-action 'none'; frame-ancestors 'none'"
        );
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        let html = std::str::from_utf8(&bytes).unwrap();
        assert!(html.contains("Unsaved heading"));
        assert!(html.contains("Unchanged sibling"));
        assert!(!html.contains("Saved heading"));
        let saved = fly_leptos::render_section_preview(&workspace.document(), None).unwrap();
        assert!(saved.contains("Saved heading"));
        assert!(!saved.contains("Unsaved heading"));
    }

    #[test]
    fn native_preview_button_overrides_the_form_destination_and_opens_a_new_tab() {
        let html = view! { <NativeTextPreviewButton label="Preview".to_string() /> }.to_html();
        let opening = html.split_once('>').unwrap().0;
        assert!(opening.starts_with(concat!("<", "button")));
        assert!(opening.contains("type=\"submit\""));
        assert!(opening.contains(&format!("formaction=\"{NATIVE_SYMBOL_TEXT_PREVIEW_PATH}\"")));
        assert!(opening.contains("formtarget=\"_blank\""));
    }

    #[test]
    fn native_symbol_handlers_can_mount_on_axum_form_routes() {
        use axum::{extract::DefaultBodyLimit, routing::post};

        drop(
            axum::Router::<()>::new()
                .route(NATIVE_SYMBOL_TEXT_SAVE_PATH, post(save_native_symbol_text))
                .route(
                    NATIVE_SYMBOL_TEXT_PREVIEW_PATH,
                    post(preview_native_symbol_text),
                )
                .layer(DefaultBodyLimit::max(NATIVE_SYMBOL_TEXT_FORM_LIMIT)),
        );
    }

    #[test]
    fn symbol_redirect_keeps_the_exact_locale_and_encodes_case_sensitive_identifiers() {
        let address = editor_address("fr-CA", Some("Header:Main"), Some("heading.1"));
        assert!(address.starts_with("/modules/pages?"));
        assert!(address.contains("pages_symbol_text_locale=fr-CA"));
        assert!(address.contains("pages_symbol_text_id=Header%3AMain"));
        assert!(address.ends_with("#site-symbol-text-editor"));
    }
}
