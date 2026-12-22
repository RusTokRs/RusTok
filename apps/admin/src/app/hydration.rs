//! Explicit browser hydration bootstrap for the embedded Admin profile.
//!
//! Only the guest login document renders the actual App before authentication.
//! Other routes begin with the same non-secret loading view on both sides.
//! The existing Auth provider must verify the browser session before any
//! protected module is mounted. A server snapshot is deliberately not copied
//! into the browser hydration payload.
use leptos::prelude::*;
use leptos_ui_routing::AdminRouteMount;
use rustok_ui_transport::UiTransportPath;

use crate::{Locale, app::App};

#[derive(Clone, Copy)]
pub struct InitialLocale(pub Locale);

#[component]
pub fn HydrationApp(login_document: bool, locale: Locale) -> impl IntoView {
    provide_context(AdminRouteMount("/admin"));
    provide_context(InitialLocale(locale));
    provide_context(UiTransportPath::NativeServer);

    let ready = RwSignal::new(login_document);
    let interactive = RwSignal::new(false);
    #[cfg(target_arch = "wasm32")]
    // The first browser render must match the server's non-secret shell.
    // Auth restore runs inside App only after Leptos has hydrated that shell.
    Effect::new(move |_| {
        ready.set(true);
        interactive.set(true);
    });

    view! {
        <div data-rustok-admin-bootstrap="true" inert=move || login_document && !interactive.get()>
            <Show when=move || ready.get() fallback=move || {
                let text = crate::i18n::t(Some(locale.as_str()), "app.auth.checking", "Checking your session…");
                view! { <main role="status">{text}</main> }
            }>
                <App />
            </Show>
        </div>
    }
}

/// Initialize the existing Tokio executor at host composition, before the
/// first document request. A standalone route-list builder initializes it,
/// but the embedded HTTP handler does not go through that builder.
#[cfg(feature = "embedded-hydration")]
pub fn init_executor() {
    // Another selected UI host may have initialized the same global executor.
    let _ = any_spawner::Executor::init_tokio();
}

#[cfg(feature = "embedded-hydration")]
pub async fn render_document(mut request: axum::extract::Request) -> axum::response::Response {
    use axum::{
        http::{Method, StatusCode},
        response::IntoResponse,
    };
    use rustok_auth_ui::ui::leptos::ssr::mark_private;
    use rustok_web::CspNonce;

    // The existing server middleware owns the nonce. Never generate a
    // different one in the document renderer or permit inline scripts without it.
    let Some(nonce) = request.extensions().get::<CspNonce>().cloned() else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Admin hydration nonce unavailable",
        )
            .into_response();
    };
    let head = request.method() == Method::HEAD;
    let path = request.uri().path();
    let login_document = path == "/login";
    // The embedded asset dispatcher strips the mount. The Leptos Router
    // must render the same logical route and mount as the browser.
    let original = format!(
        "/admin{}",
        request
            .uri()
            .path_and_query()
            .map_or("/", |path| path.as_str())
    );
    let Ok(uri) = original.parse() else {
        return (StatusCode::BAD_REQUEST, "Invalid Admin document address").into_response();
    };
    *request.uri_mut() = uri;
    let options = LeptosOptions::builder()
        .output_name("rustok-admin")
        .site_pkg_dir("pkg")
        .build();
    let render = leptos_axum::render_app_async_with_context(
        move || {
            provide_context(leptos::nonce::Nonce::from_value(nonce.as_str().to_owned()));
            if let Some(ui_nonce) = rustok_ui_core::UiCspNonce::new(nonce.as_str()) {
                provide_context(ui_nonce);
            }
        },
        move || hydration_shell(options.clone(), login_document),
    );
    let mut response = render(request).await;
    mark_private(&mut response);
    if head {
        *response.body_mut() = axum::body::Body::empty();
    }
    response
}

#[cfg(feature = "embedded-hydration")]
fn hydration_shell(options: LeptosOptions, login_document: bool) -> impl IntoView {
    // The SSR/bootstrap locale must not be inferred from browser-only storage.
    // The preference provider reapplies the browser preference after hydration.
    let locale = Locale::En;
    let mode = if login_document { "login" } else { "deferred" };
    view! {
        <!DOCTYPE html>
        <html lang=locale.as_str()>
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                <title>"RusTok Admin"</title>
                <link rel="stylesheet" href="/admin/output.css"/>
                <script type="module" src="/richtext/frame/leptos-adapter.mjs"></script>
                <HydrationScripts options=options root="/admin"/>
            </head>
            <body data-rustok-admin-hydrate=mode>
                <HydrationApp login_document=login_document locale=locale/>
            </body>
        </html>
    }
}
