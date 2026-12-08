//! Native, independent layout assignment form. It never submits page content.

use axum::{
    Extension, Form,
    extract::{Path, Query},
    http::{StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use leptos::prelude::*;
use rustok_auth_ui::{model::AuthSession, ui::leptos::ServerAuthSnapshot};
use rustok_ui_core::{AdminQueryKey, UiRouteContext, encode_ui_query_pairs};
use rustok_ui_leptos::{Button, Input, Select, SelectOption};
use serde::Deserialize;
use uuid::Uuid;

use crate::{core::page_layout_assignment_href, effective_permissions_grant, i18n::t, transport};

pub const PAGE_LAYOUT_ASSIGNMENT_FORM_LIMIT: usize = 4096;

#[derive(Debug, Deserialize)]
pub struct LayoutAssignmentQuery {
    ui_locale: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutAssignmentForm {
    tenant: String,
    csrf: String,
    key: String,
    version: i32,
    ui_locale: String,
    preview_locale: Option<String>,
    intent: LayoutAssignmentIntent,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum LayoutAssignmentIntent {
    Save,
    Preview,
}

fn verified_editor(auth: ServerAuthSnapshot) -> Result<AuthSession, StatusCode> {
    let (Some(session), Some(user)) = (auth.session, auth.user) else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    if user.email_verification_required
        || !effective_permissions_grant(&user.permissions, "pages:update")
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(session)
}

fn no_store(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        header::HeaderValue::from_static("no-referrer"),
    );
    response
}

fn ui_locale(value: Option<&str>) -> String {
    value
        .and_then(rustok_ui_i18n::normalize_locale_tag)
        .unwrap_or_else(|| "en".to_string())
}

async fn load_options(
    session: &AuthSession,
    page_id: &str,
) -> Result<crate::model::PageLayoutAssignmentOptions, transport::TransportError> {
    transport::fetch_layout_assignment_options(
        Some(session.token.clone()),
        Some(session.tenant.clone()),
        page_id,
    )
    .await
}

pub async fn edit_layout_assignment(
    Extension(auth): Extension<ServerAuthSnapshot>,
    Path(page_id): Path<Uuid>,
    Query(query): Query<LayoutAssignmentQuery>,
) -> Response {
    let locale = ui_locale(query.ui_locale.as_deref());
    let can_preview = auth
        .user
        .as_ref()
        .is_some_and(|user| effective_permissions_grant(&user.permissions, "pages:read"));
    let session = match verified_editor(auth) {
        Ok(session) => session,
        Err(status) => {
            return no_store((
                status,
                t(
                    Some(&locale),
                    "pages.assignLayout.denied",
                    "A verified Pages editor session is required.",
                ),
            ));
        }
    };
    let page_id = page_id.to_string();
    let Ok(data) = load_options(&session, &page_id).await else {
        return problem(
            StatusCode::BAD_REQUEST,
            &page_id,
            &locale,
            "pages.assignLayout.loadFailed",
            "The page layout choices could not be loaded.",
        );
    };
    if data.page_id != page_id || data.version < 1 {
        return problem(
            StatusCode::BAD_GATEWAY,
            &page_id,
            &locale,
            "pages.assignLayout.loadFailed",
            "The page layout choices could not be loaded.",
        );
    }
    let Some(secret) = crate::csrf_secret_from_access_token(&session.token) else {
        return problem(
            StatusCode::FORBIDDEN,
            &page_id,
            &locale,
            "pages.assignLayout.denied",
            "A verified Pages editor session is required.",
        );
    };
    let csrf = crate::derive_csrf_token(&secret);
    let action = page_layout_assignment_href(&page_id, Some(&locale));
    Owner::new().with(move || {
    let message_locale = StoredValue::new(locale.clone());
    let msg = move |key, fallback| t(Some(&message_locale.get_value()), key, fallback);
    let current = if data.current_layout.is_empty() {
        "default"
    } else {
        &data.current_layout
    };
    let unavailable = !data.layout_keys.iter().any(|key| key == current);
    let options = data
        .layout_keys
        .iter()
        .filter(|key| key.as_str() != current)
        .map(|key| SelectOption::new(key, key))
        .collect::<Vec<_>>();
    let choices_label = msg("pages.assignLayout.choice", "Choose another layout");
    let has_alternatives = !options.is_empty();
    let preview_languages = data.locales.iter().map(|locale| SelectOption::new(locale, locale)).collect::<Vec<_>>();
    let preview_locale = data.locales.iter().find(|code| **code == locale)
        .or_else(|| data.locales.first()).cloned().unwrap_or_default();
    let may_preview = !preview_languages.is_empty() && can_preview;
    let body = view! {
        <p>{msg("pages.assignLayout.current", "Current layout")}{": "}<strong>{current.to_string()}</strong></p>
        <p>{msg("pages.assignLayout.locales", "Page languages")}{": "}{data.locales.join(", ")}</p>
        <p>{msg("pages.assignLayout.help", "Only layouts available in every page language are listed. This does not publish the page or change its content.")}</p>
        {unavailable.then(|| view! {
            <p role="status">{msg("pages.assignLayout.unavailable", "The current layout is not available among the possible choices.")}</p>
        })}
        {if has_alternatives {
            view! {
                <form method="post" action=action>
                    <Input r#type="hidden" name="tenant" default_value=session.tenant render_value=true />
                    <Input r#type="hidden" name="csrf" default_value=csrf render_value=true />
                    <Input r#type="hidden" name="version" default_value=data.version.to_string() render_value=true />
                    <Input r#type="hidden" name="ui_locale" default_value=locale.clone() render_value=true />
                    <label for="assign-layout-key">{choices_label.clone()}</label>
                    <Select id="assign-layout-key" name="key" options=options placeholder=choices_label required=true />
                    {may_preview.then(|| view! {
                        <div>
                            <label for="assign-layout-preview-locale">{msg("pages.assignLayout.previewLocale", "Preview language")}</label>
                            <Select id="assign-layout-preview-locale" name="preview_locale" options=preview_languages default_value=preview_locale />
                            <Button r#type="submit" variant=rustok_ui_leptos::ButtonVariant::Outline
                                name="intent" attr:value="preview" attr:formtarget="_blank">
                                {msg("pages.assignLayout.preview", "Preview in a new tab")}
                            </Button>
                            <p>{msg("pages.assignLayout.previewHelp", "Preview uses the saved working copy. Unsaved editor changes and remote media are not shown.")}</p>
                        </div>
                    })}
                    <Button r#type="submit" name="intent" attr:value="save">{msg("pages.assignLayout.save", "Save layout assignment")}</Button>
                </form>
            }.into_any()
        } else {
            view! { <p>{msg("pages.assignLayout.noAlternative", "No other layout is available.")}</p> }.into_any()
        }}
    };
    document(StatusCode::OK, &page_id, &locale, body)
    })
}

pub async fn save_layout_assignment(
    Extension(auth): Extension<ServerAuthSnapshot>,
    Path(page_id): Path<Uuid>,
    Form(input): Form<LayoutAssignmentForm>,
) -> Response {
    let locale = ui_locale(Some(&input.ui_locale));
    let page_id = page_id.to_string();
    let session = match verified_editor(auth) {
        Ok(session) => session,
        Err(status) => {
            return no_store((
                status,
                t(
                    Some(&locale),
                    "pages.assignLayout.denied",
                    "A verified Pages editor session is required.",
                ),
            ));
        }
    };
    if session.tenant != input.tenant
        || !crate::csrf_secret_from_access_token(&session.token)
            .is_some_and(|secret| crate::verify_csrf_token(&secret, &input.csrf))
    {
        return no_store((
            StatusCode::FORBIDDEN,
            t(
                Some(&locale),
                "pages.assignLayout.denied",
                "A verified Pages editor session is required.",
            ),
        ));
    }
    if input.intent == LayoutAssignmentIntent::Preview {
        let Some(preview_locale) = input.preview_locale.as_deref() else {
            return problem(
                StatusCode::UNPROCESSABLE_ENTITY,
                &page_id,
                &locale,
                "pages.assignLayout.previewLanguageMissing",
                "Choose a language available on this page.",
            );
        };
        return preview_layout_assignment(&session, &page_id, &locale, &input, preview_locale)
            .await;
    }

    let data = match load_options(&session, &page_id).await {
        Ok(data) if data.page_id == page_id => data,
        _ => {
            return problem(
                StatusCode::BAD_REQUEST,
                &page_id,
                &locale,
                "pages.assignLayout.loadFailed",
                "The page layout choices could not be loaded.",
            );
        }
    };
    if let Err(status) = decision(&data, &input) {
        return problem(
            status,
            &page_id,
            &locale,
            "pages.assignLayout.stale",
            "The page or its available layouts changed. Reopen the form before trying again.",
        );
    }
    let result = transport::save_page_layout_assignment(
        Some(session.token),
        Some(session.tenant),
        &page_id,
        input.version,
        &input.key,
    )
    .await;
    if matches!(result, Ok((id, version, template)) if id == page_id && version > input.version && template == input.key)
    {
        no_store(Redirect::to(&page_layout_assignment_href(
            &page_id,
            Some(&locale),
        )))
    } else {
        problem(
            StatusCode::BAD_GATEWAY,
            &page_id,
            &locale,
            "pages.assignLayout.unconfirmed",
            "The save was not confirmed. Open the current assignment before retrying.",
        )
    }
}

async fn preview_layout_assignment(
    session: &AuthSession,
    page_id: &str,
    ui_locale: &str,
    input: &LayoutAssignmentForm,
    preview_locale: &str,
) -> Response {
    match transport::preview_page_layout_assignment(
        Some(session.token.clone()),
        Some(session.tenant.clone()),
        page_id,
        &input.key,
        preview_locale,
        input.version,
    )
    .await
    {
        Ok(Some(html)) => match crate::preview::isolated_layout_preview_response(&html) {
            Ok(response) => response,
            Err(_) => problem(
                StatusCode::BAD_GATEWAY,
                page_id,
                ui_locale,
                "pages.assignLayout.previewFailed",
                "The layout preview could not be rendered. No changes were saved.",
            ),
        },
        Ok(None) => problem(
            StatusCode::NOT_FOUND,
            page_id,
            ui_locale,
            "pages.assignLayout.previewEmpty",
            "This language has no saved Fly document to preview.",
        ),
        Err(error)
            if error
                .extensions
                .as_ref()
                .and_then(|value| value.code.as_deref())
                == Some("PAGE_METADATA_VERSION_CONFLICT") =>
        {
            problem(
                StatusCode::CONFLICT,
                page_id,
                ui_locale,
                "pages.assignLayout.stale",
                "The page or its available layouts changed. Reopen the form before trying again.",
            )
        }
        Err(_) => problem(
            StatusCode::UNPROCESSABLE_ENTITY,
            page_id,
            ui_locale,
            "pages.assignLayout.previewFailed",
            "The layout preview could not be rendered. No changes were saved.",
        ),
    }
}

fn decision(
    data: &crate::model::PageLayoutAssignmentOptions,
    input: &LayoutAssignmentForm,
) -> Result<(), StatusCode> {
    if input.version < 1 || data.version != input.version {
        return Err(StatusCode::CONFLICT);
    }
    if input.key == data.current_layout
        || (input.key == "default" && data.current_layout.is_empty())
        || !data.layout_keys.contains(&input.key)
    {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    Ok(())
}

fn problem(status: StatusCode, page_id: &str, locale: &str, key: &str, fallback: &str) -> Response {
    let href = page_layout_assignment_href(page_id, Some(locale));
    let body = view! {
        <p role="alert">{t(Some(locale), key, fallback)}</p>
        <p><a href=href>{t(Some(locale), "pages.assignLayout.reopen", "Open current assignment")}</a></p>
    };
    document(status, page_id, locale, body)
}

fn document(status: StatusCode, page_id: &str, locale: &str, body: impl IntoView) -> Response {
    let title = t(
        Some(locale),
        "pages.assignLayout.title",
        "Change page layout",
    );
    let back = t(
        Some(locale),
        "pages.assignLayout.back",
        "Open page workspace",
    );
    let route = UiRouteContext {
        locale: Some(locale.to_string()),
        ..Default::default()
    };
    let href = format!(
        "{}?{}",
        route.module_route_base("pages"),
        encode_ui_query_pairs(&[(AdminQueryKey::PageId.as_str(), page_id)])
    );
    let document = view! {
        <html lang=locale.to_owned()>
            <head><meta charset="utf-8"/><meta name="viewport" content="width=device-width, initial-scale=1"/><title>{title.clone()}</title></head>
            <body>
                <main>
                    <h1>{title}</h1>
                    {body}
                    <p><a href=href>{back}</a></p>
                </main>
            </body>
        </html>
    };
    no_store((
        status,
        Html(format!("<!doctype html>{}", document.to_html())),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_post_requires_the_observed_version_and_an_explicit_available_change() {
        let options = crate::model::PageLayoutAssignmentOptions {
            page_id: Uuid::new_v4().to_string(),
            version: 3,
            current_layout: "retired".into(),
            locales: vec!["en".into(), "fr-CA".into()],
            layout_keys: vec!["default".into(), "bilingual".into()],
        };
        let mut input = LayoutAssignmentForm {
            tenant: "site".into(),
            csrf: "verified-by-handler".into(),
            key: "default".into(),
            version: 3,
            ui_locale: "en".into(),
            preview_locale: None,
            intent: LayoutAssignmentIntent::Save,
        };
        assert_eq!(decision(&options, &input), Ok(()));
        input.key = "not-available".into();
        assert_eq!(
            decision(&options, &input),
            Err(StatusCode::UNPROCESSABLE_ENTITY)
        );
        input.key = "bilingual".into();
        input.version = 2;
        assert_eq!(decision(&options, &input), Err(StatusCode::CONFLICT));
    }

    #[tokio::test]
    async fn anonymous_native_requests_are_not_cacheable() {
        let response = edit_layout_assignment(
            Extension(ServerAuthSnapshot::default()),
            Path(Uuid::new_v4()),
            Query(LayoutAssignmentQuery { ui_locale: None }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    }
}
