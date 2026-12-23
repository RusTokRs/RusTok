/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

#[cfg(all(feature = "ssr", not(any(feature = "csr", feature = "hydrate"))))]
// Leptos can schedule local tasks while rendering nested admin routes. The
// standalone host runs those tasks on the same runtime as its Axum requests.
#[tokio::main(flavor = "local")]
async fn main() {
    use axum::{
        Extension, Json, Router,
        extract::{DefaultBodyLimit, Path},
        http::{HeaderMap, StatusCode, header::AUTHORIZATION},
        middleware,
        routing::{get, post},
    };
    use leptos::logging::log;
    use leptos::prelude::*;
    use leptos_axum::{LeptosRoutes, generate_route_list};
    use rustok_admin::app::{
        App, DRAFT_SESSION_PRUNE_INTERVAL, admin_security_headers,
        auth_ssr::{
            bearer_tenant_slug_from_headers, bearer_token_from_headers, single_header_value,
            verify_auth_snapshot,
        },
        request_auth_snapshot, request_csp_nonce, shell, spawn_draft_session_prune,
        validate_admin_security_profile,
    };
    use rustok_auth_ui::model::AuthError;
    use rustok_auth_ui::ui::leptos::{
        ServerAuthSnapshot, provide_server_auth_snapshot,
        ssr::{ADMIN_SIGN_OUT_FORM_LIMIT, ADMIN_SIGN_OUT_FORM_PATH, admin_sign_out_form},
    };
    use rustok_pages_admin::{
        BrowserIntentEnvelope, DOCUMENT_LOCALE_QUERY_KEY, DraftSessionOwner, FLY_CSRF_HEADER_NAME,
        PagesBrowserIntentAccessError, PagesBrowserIntentProblem, PagesBrowserIntentResponse,
        PagesBuilderSaveSnapshot, PagesSectionBlockAdmission, csrf_secret_from_access_token,
        dispatch_pages_browser_intent_with_sections, fetch_pages_builder_rollout_snapshot,
        pages_editor_capabilities_for_snapshot, pages_editor_capability_policy_from_effective,
        pages_intent_uses_blog_editorial, pages_intent_uses_forum_workspace,
        pages_intent_uses_shop_catalog, verify_csrf_token,
    };
    use serde_json::{Value, json};

    async fn page_builder_intent(
        Path(page_id): Path<String>,
        // Inserted by `verify_auth_snapshot`, which performed the
        // single server-side refresh-cookie exchange for this request
        // and propagates rotation on the response.
        Extension(auth): Extension<ServerAuthSnapshot>,
        headers: HeaderMap,
        axum::extract::RawQuery(query): axum::extract::RawQuery,
        Json(envelope): Json<BrowserIntentEnvelope>,
    ) -> Result<Json<PagesBrowserIntentResponse>, (StatusCode, Json<Value>)> {
        // One authority per request. A Bearer API request must provide its own tenant header;
        // it never inherits the tenant from an ambient browser session. A request without an
        // Authorization header is the standalone admin's browser session and requires a valid
        // `x-csrf-token` derived from that verified session to protect cookie authentication.
        let (token, tenant_slug) = if headers.contains_key(AUTHORIZATION) {
            let token = bearer_token_from_headers(&headers).ok_or_else(|| {
                auth_error(
                    StatusCode::UNAUTHORIZED,
                    "Authorization header must contain one valid Bearer token",
                )
            })?;
            let tenant_slug = bearer_tenant_slug_from_headers(&headers).ok_or_else(|| {
                auth_error(
                    StatusCode::BAD_REQUEST,
                    "Page Builder Bearer authentication requires one x-tenant-slug header",
                )
            })?;
            (token, tenant_slug)
        } else {
            let session = auth.session.as_ref().ok_or_else(|| {
                auth_error(
                    StatusCode::UNAUTHORIZED,
                    "Page Builder access token is missing",
                )
            })?;
            let csrf_header = single_header_value(&headers, FLY_CSRF_HEADER_NAME);
            // The CSRF secret is the session id: stable across refresh-token rotation
            // (unlike the access token), unguessable, and only ever embedded into pages this
            // host renders for the authenticated browser. The page that embeds it derives it
            // with the same helper, so the two sides cannot drift apart.
            let csrf_secret = csrf_secret_from_access_token(&session.token).ok_or_else(|| {
                auth_error(
                    StatusCode::FORBIDDEN,
                    "Page Builder session has no session id to verify a CSRF token against",
                )
            })?;
            match csrf_header {
                Some(client_csrf) if verify_csrf_token(&csrf_secret, &client_csrf) => {
                    (session.token.clone(), session.tenant.clone())
                }
                Some(_) => {
                    return Err(auth_error(
                        StatusCode::FORBIDDEN,
                        "Page Builder CSRF token is invalid",
                    ));
                }
                None => {
                    return Err(auth_error(
                        StatusCode::FORBIDDEN,
                        "Page Builder intent requires a valid CSRF token",
                    ));
                }
            }
        };
        let verified_user =
            rustok_auth_ui::transport::fetch_current_user(token.clone(), tenant_slug.clone())
                .await
                .map_err(auth_transport_error)?
                .ok_or_else(|| {
                    auth_error(StatusCode::UNAUTHORIZED, "Authenticated user was not found")
                })?;
        let role_capabilities =
            pages_editor_capability_policy_from_effective(&verified_user.permissions).evaluate();
        let rollout =
            fetch_pages_builder_rollout_snapshot(Some(token.clone()), Some(tenant_slug.clone()))
                .await
                .map_err(|error| {
                    auth_error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        format!("Pages Page Builder rollout snapshot unavailable: {error}"),
                    )
                })?;
        let editor_capabilities =
            pages_editor_capabilities_for_snapshot(role_capabilities, &rollout);
        let default_locale = single_header_value(&headers, "accept-language")
            .and_then(|header| {
                rustok_ui_i18n::preferred_catalog_locale_from_accept_language(Some(header.as_str()))
            })
            .unwrap_or_else(|| "en".to_string());
        let query: Vec<(String, String)> =
            serde_urlencoded::from_str(query.as_deref().unwrap_or_default()).map_err(|_| {
                auth_error(
                    StatusCode::BAD_REQUEST,
                    "The editor address could not be read",
                )
            })?;
        let mut locales = query
            .iter()
            .filter(|(key, _)| key == DOCUMENT_LOCALE_QUERY_KEY);
        let document_locale = locales.next().map(|(_, value)| value.clone());
        if locales.next().is_some()
            || document_locale
                .as_ref()
                .is_none_or(|value| value.trim().is_empty())
        {
            return Err(auth_error(
                StatusCode::BAD_REQUEST,
                "The editor address requires one document locale; reload the page",
            ));
        }
        // Palette admission mirrors the editor's effective module projection.
        // A caller cannot self-report module availability or reuse a stale draft to enable it.
        let section_blocks = if editor_capabilities.edit
            && (pages_intent_uses_shop_catalog(&envelope)
                || pages_intent_uses_blog_editorial(&envelope)
                || pages_intent_uses_forum_workspace(&envelope))
        {
            let modules =
                rustok_admin::features::modules::transport::fetch_module_navigation_slugs(
                    Some(token.clone()),
                    Some(tenant_slug.clone()),
                    Some(rustok_ui_transport::UiTransportPath::Graphql),
                )
                .await
                .map_err(|_| {
                    auth_error(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "Published section block availability could not be verified",
                    )
                })?;
            PagesSectionBlockAdmission::from_enabled_modules(modules.iter().map(String::as_str))
        } else {
            PagesSectionBlockAdmission::default()
        };
        let snapshot = PagesBuilderSaveSnapshot {
            token: Some(token),
            tenant_slug: Some(tenant_slug.clone()),
            page_id,
            document_locale,
            default_locale,
            // Bind the draft session to the verified caller (audit §2.5):
            // other users — including cross-tenant ones — cannot load or
            // commit this session even with the token.
            owner: Some(DraftSessionOwner {
                tenant_id: tenant_slug,
                user_id: verified_user.id,
            }),
        };
        dispatch_pages_browser_intent_with_sections(
            snapshot,
            envelope,
            editor_capabilities,
            section_blocks,
        )
        .await
        .map(Json)
        .map_err(page_builder_error)
    }

    fn auth_transport_error(error: AuthError) -> (StatusCode, Json<Value>) {
        let status = match &error {
            AuthError::Unauthorized | AuthError::InvalidCredentials => StatusCode::UNAUTHORIZED,
            AuthError::Network => StatusCode::BAD_GATEWAY,
            AuthError::Http(status) => {
                StatusCode::from_u16(*status).unwrap_or(StatusCode::BAD_GATEWAY)
            }
        };
        auth_error(status, error.to_string())
    }

    fn auth_error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
        (
            status,
            Json(json!({
                "error": message.into(),
                "status": status.as_u16(),
            })),
        )
    }

    /// The parameters of a preview address.
    struct PreviewQuery {
        draft: Option<String>,
        locale: Option<String>,
        document_locale: Option<String>,
        runtime_context: Value,
        runtime_scenario: Option<String>,
    }

    /// Parses either `?locale=…` for a saved working document or the editor's
    /// `?draft=…&runtime_context=…&runtime_scenario=…` without a serde extractor, because a
    /// malformed runtime context is a 400 with a message rather than a rejection the browser cannot
    /// read.
    ///
    /// A context that cannot be parsed is refused rather than replaced: the preview would otherwise
    /// render under a context the caller did not ask for, which is a preview of a different page
    /// than the editor is showing.
    fn preview_query(query: Option<&str>) -> Result<PreviewQuery, (StatusCode, Json<Value>)> {
        let mut draft = None;
        let mut locale = None;
        let mut document_locale = None;
        let mut has_editor_parameters = false;
        let mut runtime_scenario = None;
        let mut runtime_context = Value::Object(serde_json::Map::new());
        let pairs: Vec<(String, String)> = serde_urlencoded::from_str(query.unwrap_or_default())
            .map_err(|error| {
                auth_error(
                    StatusCode::BAD_REQUEST,
                    format!("The preview address could not be read: {error}"),
                )
            })?;
        for (key, value) in pairs {
            has_editor_parameters |= matches!(
                key.as_str(),
                "draft" | "runtime_scenario" | "runtime_context" | DOCUMENT_LOCALE_QUERY_KEY
            );
            match key.as_str() {
                "locale" => {
                    if value.trim().is_empty() || locale.replace(value).is_some() {
                        return Err(auth_error(
                            StatusCode::BAD_REQUEST,
                            "The saved preview requires one nonempty document locale",
                        ));
                    }
                }
                DOCUMENT_LOCALE_QUERY_KEY => {
                    if value.trim().is_empty() || document_locale.replace(value).is_some() {
                        return Err(auth_error(
                            StatusCode::BAD_REQUEST,
                            "The editor preview requires one document locale",
                        ));
                    }
                }
                "draft" if !value.is_empty() => draft = Some(value),
                "runtime_scenario" if !value.is_empty() => runtime_scenario = Some(value),
                "runtime_context" if !value.is_empty() => {
                    runtime_context = serde_json::from_str(&value).map_err(|error| {
                        auth_error(
                            StatusCode::BAD_REQUEST,
                            format!("The preview runtime context is not valid JSON: {error}"),
                        )
                    })?;
                }
                _ => {}
            }
        }
        if locale.is_some() && has_editor_parameters {
            return Err(auth_error(
                StatusCode::BAD_REQUEST,
                "A saved locale preview cannot be combined with editor preview parameters",
            ));
        }
        Ok(PreviewQuery {
            draft,
            locale,
            document_locale,
            runtime_context,
            runtime_scenario,
        })
    }

    fn page_builder_preview_error(
        error: rustok_pages_admin::PagesBrowserIntentError,
    ) -> (StatusCode, Json<Value>) {
        use rustok_pages_admin::PagesBrowserIntentError as Error;
        let (status, message) = match &error {
            Error::PageNotFound => (StatusCode::NOT_FOUND, "The page to preview was not found"),
            Error::LocalizedDocumentNotFound => (
                StatusCode::NOT_FOUND,
                "No saved Page Builder document exists in the requested locale",
            ),
            Error::DraftLocaleMismatch => (
                StatusCode::CONFLICT,
                "The draft does not belong to the requested page translation",
            ),
            Error::DraftUnavailable => {
                (StatusCode::CONFLICT, "The draft is unavailable or expired")
            }
            Error::DocumentUnavailable => (
                StatusCode::FORBIDDEN,
                "The document of this page is not available to this principal",
            ),
            Error::Draft(rustok_page_builder_admin::SsrDraftSessionError::OwnerMismatch) => {
                (StatusCode::FORBIDDEN, "The draft belongs to another caller")
            }
            Error::Draft(rustok_page_builder_admin::SsrDraftSessionError::PageMismatch {
                ..
            }) => (
                StatusCode::NOT_FOUND,
                "The draft does not belong to this page",
            ),
            _ => (StatusCode::BAD_REQUEST, "The preview could not be rendered"),
        };
        auth_error(status, message)
    }

    fn page_builder_error(error: PagesBrowserIntentAccessError) -> (StatusCode, Json<Value>) {
        let problem = PagesBrowserIntentProblem::from(&error);
        let status =
            StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        match serde_json::to_value(problem) {
            Ok(payload) => (status, Json(payload)),
            Err(serialization_error) => auth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Page Builder problem serialization failed: {serialization_error}"),
            ),
        }
    }

    /// Serves the server preview of a Page Builder draft as its own document.
    ///
    /// The editor's frame loads this instead of an inherited `srcdoc` document: a `srcdoc` frame is
    /// governed by the policy of the console that embeds it, and that policy names no script source
    /// and forbids style attributes, so an embed block's aspect ratio, a provider frame and a remote
    /// font would be dropped silently. Serving the preview as its own response lets it carry the
    /// published artifact's policy, derived from the stylesheet the document itself holds.
    ///
    /// The caller is the verified browser session. A frame cannot send a request header, so this
    /// read cannot require the CSRF header the intent endpoint requires of a write — and it does
    /// not need one: it changes nothing, and the session cookie is `HttpOnly; SameSite=Lax`, so a
    /// cross-site frame does not carry it and a cross-site link that does bring it can only cause a
    /// read the browser renders in a frame the other site cannot see into.
    async fn page_builder_preview(
        Path(page_id): Path<String>,
        Extension(auth): Extension<ServerAuthSnapshot>,
        headers: HeaderMap,
        axum::extract::RawQuery(query): axum::extract::RawQuery,
    ) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
        let session = auth.session.as_ref().ok_or_else(|| {
            auth_error(
                StatusCode::UNAUTHORIZED,
                "Page Builder access token is missing",
            )
        })?;
        let query = preview_query(query.as_deref())?;
        // The principal is the one this request's single verified exchange produced. The intent
        // endpoint re-reads the profile because it creates or commits a draft session; a read
        // does not need a second round trip to know who is asking, and the draft session the
        // editor minted carries the id of this same exchange, so the owner check still matches.
        let verified_user = auth.user.clone().ok_or_else(|| {
            auth_error(StatusCode::UNAUTHORIZED, "Authenticated user was not found")
        })?;
        let default_locale = single_header_value(&headers, "accept-language")
            .and_then(|header| {
                rustok_ui_i18n::preferred_catalog_locale_from_accept_language(Some(header.as_str()))
            })
            .unwrap_or_else(|| "en".to_string());

        let snapshot = PagesBuilderSaveSnapshot {
            token: Some(session.token.clone()),
            tenant_slug: Some(session.tenant.clone()),
            page_id,
            document_locale: query.document_locale,
            default_locale,
            // The owner is the caller this host verified. Without it the store would return a
            // session to whoever holds its token.
            owner: Some(DraftSessionOwner {
                tenant_id: session.tenant.clone(),
                user_id: verified_user.id,
            }),
        };
        let is_saved_review = query.locale.is_some();
        let preview = match query.locale {
            Some(locale) => {
                rustok_pages_admin::render_saved_locale_preview(snapshot, &locale).await
            }
            None => {
                rustok_pages_admin::render_server_preview(
                    snapshot,
                    rustok_pages_admin::pages_server_preview_store(),
                    query.draft.as_deref(),
                    query.runtime_context,
                    query.runtime_scenario,
                )
                .await
            }
        }
        .map_err(page_builder_preview_error)?;

        let mut response = rustok_pages_admin::pages_server_preview_response(&preview.html)
            .map_err(|error| auth_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        if is_saved_review {
            // Keep the renderer's existing CSP and apply this additional policy
            // so a form in a shared symbol cannot be submitted from the review.
            response.headers_mut().append(
                axum::http::header::CONTENT_SECURITY_POLICY,
                axum::http::HeaderValue::from_static("form-action 'none'"),
            );
        }
        Ok(response)
    }

    /// Read-only, authenticated preview of the layout form's unsaved slots.
    async fn page_layout_draft_preview(
        Extension(auth): Extension<ServerAuthSnapshot>,
        axum::extract::RawQuery(query): axum::extract::RawQuery,
    ) -> Result<axum::response::Response, (StatusCode, Json<Value>)> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct DraftLayoutQuery {
            locale: String,
            header: String,
            footer: String,
        }

        let session = auth
            .session
            .as_ref()
            .filter(|_| auth.user.is_some())
            .ok_or_else(|| {
                auth_error(
                    StatusCode::UNAUTHORIZED,
                    "Layout preview requires an authenticated session",
                )
            })?;
        let query = query
            .as_deref()
            .filter(|query| query.len() <= 8192)
            .ok_or_else(|| {
                auth_error(
                    StatusCode::BAD_REQUEST,
                    "Missing or oversized layout preview address",
                )
            })?;
        let query: DraftLayoutQuery = serde_urlencoded::from_str(query)
            .map_err(|_| auth_error(StatusCode::BAD_REQUEST, "Invalid layout preview address"))?;
        // Fly symbol identifiers cannot contain a comma; the Pages owner
        // validates identifiers, slot bounds, locale and catalog scope.
        let split_slots = |ids: &str| {
            if ids.is_empty() {
                Vec::new()
            } else {
                ids.split(',').map(str::to_owned).collect()
            }
        };
        let html = rustok_pages_admin::fetch_layout_draft_preview(
            session.token.clone(),
            session.tenant.clone(),
            query.locale,
            split_slots(&query.header),
            split_slots(&query.footer),
        )
        .await
        .map_err(|error| {
            auth_error(
                StatusCode::UNPROCESSABLE_ENTITY,
                format!("Layout preview could not be rendered: {}", error.error),
            )
        })?;
        let mut response = rustok_pages_admin::pages_server_preview_response(&html)
            .map_err(|error| auth_error(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
        response.headers_mut().append(
            axum::http::header::CONTENT_SECURITY_POLICY,
            axum::http::HeaderValue::from_static("form-action 'none'"),
        );
        Ok(response)
    }

    // INVARIANT: security profile must be valid on startup; failure indicates configuration corruption
    validate_admin_security_profile().expect("valid standalone admin security profile");
    let cargo_toml = if std::path::Path::new("apps/admin/Cargo.toml").exists() {
        Some("apps/admin/Cargo.toml")
    } else {
        None
    };
    // INVARIANT: Leptos configuration must be parseable at startup
    let configuration = get_configuration(cargo_toml).expect("Leptos SSR configuration");
    let address = configuration.leptos_options.site_addr;
    let options = configuration.leptos_options;
    let routes = generate_route_list(App);
    let mut seen_paths = std::collections::HashSet::new();
    let mut unique_routes = Vec::new();
    for route in routes {
        if seen_paths.insert(route.path().to_string()) {
            unique_routes.push(route);
        }
    }
    let index_upstream = rustok_index_admin::transport::IndexAdminUpstream::new(
        &rustok_admin::shared::api::api_base_url(),
    );
    let application = Router::new()
        .route("/health", get(|| async { StatusCode::OK }))
        .route(
            rustok_admin::app::preferences::PREFERENCES_PATH,
            post(rustok_admin::app::preferences::update_preferences).layer(DefaultBodyLimit::max(
                rustok_admin::app::preferences::PREFERENCES_FORM_LIMIT,
            )),
        )
        .route(
            ADMIN_SIGN_OUT_FORM_PATH,
            post(admin_sign_out_form).layer(DefaultBodyLimit::max(ADMIN_SIGN_OUT_FORM_LIMIT)),
        )
        .route(
            "/api/admin/pages/{page_id}/builder/intents",
            post(page_builder_intent),
        )
        // A preview is its own document with its own policy, so it is a route and not a value
        // embedded into the console's document.
        .route(
            "/api/admin/pages/{page_id}/preview",
            get(page_builder_preview),
        )
        .route(
            rustok_pages_admin::LAYOUT_DRAFT_PREVIEW_PATH,
            get(page_layout_draft_preview),
        )
        .route(
            rustok_pages_admin::NATIVE_SYMBOL_TEXT_SAVE_PATH,
            post(rustok_pages_admin::save_native_symbol_text).layer(DefaultBodyLimit::max(
                rustok_pages_admin::NATIVE_SYMBOL_TEXT_FORM_LIMIT,
            )),
        )
        .route(
            rustok_pages_admin::NATIVE_SYMBOL_TEXT_PREVIEW_PATH,
            post(rustok_pages_admin::preview_native_symbol_text).layer(DefaultBodyLimit::max(
                rustok_pages_admin::NATIVE_SYMBOL_TEXT_FORM_LIMIT,
            )),
        )
        .route(
            rustok_pages_admin::NATIVE_LAYOUT_EDIT_PATH,
            post(rustok_pages_admin::edit_native_layout).layer(DefaultBodyLimit::max(
                rustok_pages_admin::NATIVE_LAYOUT_FORM_LIMIT,
            )),
        )
        .route(
            rustok_pages_admin::PAGE_LAYOUT_ASSIGNMENT_PATH,
            get(rustok_pages_admin::edit_layout_assignment)
                .post(rustok_pages_admin::save_layout_assignment)
                .layer(DefaultBodyLimit::max(
                    rustok_pages_admin::PAGE_LAYOUT_ASSIGNMENT_FORM_LIMIT,
                )),
        )
        .leptos_routes_with_context(
            &options,
            unique_routes,
            move || {
                let snapshot = use_context::<axum::http::request::Parts>()
                    .map(|parts| request_auth_snapshot(&parts))
                    .unwrap_or_default();
                provide_server_auth_snapshot(snapshot);
                provide_context(rustok_pages_admin::NativeSymbolTextEditorMounted);
                provide_context(rustok_pages_admin::NativeLayoutEditorMounted);
                provide_context(rustok_ui_transport::UiTransportPath::Graphql);
                provide_context(index_upstream.clone());
                if let Some(nonce) = request_csp_nonce() {
                    // Module surfaces cannot name the Axum-side nonce type. They read the UI
                    // contract and put the value on the inline elements they render.
                    if let Some(ui_nonce) = rustok_ui_core::UiCspNonce::new(nonce.as_str()) {
                        provide_context(ui_nonce);
                    }
                    provide_context(nonce);
                }
            },
            {
                let options = options.clone();
                move || shell(options.clone())
            },
        )
        .fallback(leptos_axum::file_and_error_handler(shell))
        .with_state(options)
        .layer(middleware::from_fn(verify_auth_snapshot))
        .layer(middleware::from_fn(admin_security_headers));

    // Draft sessions expire and are capped only when something calls `prune`; the intent
    // endpoint touches a session only for a browser that asks. Without this loop an abandoned
    // draft outlives its TTL until the process restarts.
    spawn_draft_session_prune(DRAFT_SESSION_PRUNE_INTERVAL);

    log!("RusTok admin SSR listening on http://{address}");
    // INVARIANT: binding TCP address is required for HTTP service startup
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .expect("bind admin SSR address");
    // INVARIANT: axum server loop runs for the process lifetime
    axum::serve(listener, application.into_make_service())
        .await
        .expect("serve admin SSR application");
}

#[cfg(feature = "csr")]
fn main() {
    use leptos::prelude::*;
    use rustok_admin::app::App;

    console_error_panic_hook::set_once();
    if let Err(error) = console_log::init_with_level(log::Level::Debug) {
        web_sys::console::warn_1(&format!("console_log init: {error}").into());
    }
    mount_to_body(|| {
        // The server host hands the response nonce to module surfaces from the request. In the
        // browser there is no request: the host that served this document put the nonce on the
        // script that booted the application, and the same contract is filled from there.
        if let Some(nonce) = document_csp_nonce() {
            provide_context(nonce);
        }
        view! { <App /> }
    });
}

/// The nonce of the document the application runs in, read from a script the host trusted.
///
/// A browser empties the `nonce` content attribute of an element once it is connected under a
/// policy delivered in a header, and keeps the value on the `nonce` property. The attribute
/// stays present, so the selector finds the element and the property gives the value. A document
/// served without a nonce (a development server) has no such script and provides nothing.
#[cfg(feature = "csr")]
fn document_csp_nonce() -> Option<rustok_ui_core::UiCspNonce> {
    use wasm_bindgen::JsValue;
    use web_sys::js_sys::Reflect;

    let script = web_sys::window()?
        .document()?
        .query_selector("script[nonce]")
        .ok()??;
    let nonce = Reflect::get(&script, &JsValue::from_str("nonce"))
        .ok()?
        .as_string()?;
    rustok_ui_core::UiCspNonce::new(&nonce)
}

// The hydrate bundle is the cdylib; HydrationScripts explicitly calls its
// exported hydrate function after loading server-rendered HTML.
#[cfg(all(feature = "hydrate", not(feature = "csr")))]
fn main() {}

#[cfg(not(any(feature = "ssr", feature = "csr", feature = "hydrate")))]
fn main() {
    eprintln!("Enable one of the `ssr`, `csr`, or `hydrate` admin runtime features.");
}
