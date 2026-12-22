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
pub fn HydrationApp(
    login_document: bool,
    locale: Locale,
    #[prop(optional_no_strip)] document_binding: Option<String>,
) -> impl IntoView {
    provide_context(AdminRouteMount("/admin"));
    provide_context(InitialLocale(locale));
    provide_context(UiTransportPath::NativeServer);

    #[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
    if !login_document && let Some(marker) = document_binding.as_deref() {
        use rustok_auth_ui::ui::leptos::{
            DocumentAuthHandoff, DocumentAuthHandoffStatus, provide_auth_context,
        };
        // One canonical Auth owner, shared by the subsequently mounted App.
        // The handoff observes this owner; it never implements a cookie
        // exchange or derives authority from the marker.
        let auth = provide_auth_context(None);
        let nonce = use_context::<rustok_ui_core::UiCspNonce>();
        let handoff = DocumentAuthHandoff::start(
            auth,
            marker,
            nonce.as_ref().map_or("", |nonce| nonce.as_str()),
        );
        provide_context(handoff.clone());
        // Diagnostic only. Protected data consumers must use the live
        // handoff, not this attribute, and independently compare policy/data.
        Effect::new(move |_| {
            let status = match handoff.status() {
                DocumentAuthHandoffStatus::Pending => "pending",
                DocumentAuthHandoffStatus::Admitted => "admitted",
                DocumentAuthHandoffStatus::Retired => "retired",
            };
            if let Some(body) = web_sys::window()
                .and_then(|window| window.document())
                .and_then(|document| document.body())
                && body
                    .set_attribute("data-rustok-admin-document-auth", status)
                    .is_err()
            {
                tracing::debug!("Admin document comparison diagnostic unavailable");
            }
        });
    }
    #[cfg(not(all(feature = "hydrate", target_arch = "wasm32")))]
    let _ = document_binding;

    let ready = RwSignal::new(login_document);
    let interactive = RwSignal::new(false);
    #[cfg(target_arch = "wasm32")]
    // The first browser render must match the server's non-secret shell.
    // The marker observer may start the canonical owner above; App reuses
    // it after hydrating the shell. Without a marker App starts its usual owner.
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

/// Trusted server-only input from the embedded document's canonical HTTP
/// admission boundary. The owner performs verification before constructing it.
#[cfg(feature = "embedded-hydration")]
#[derive(Clone)]
pub struct AdmittedDocument {
    snapshot: rustok_auth_ui::ui::leptos::ServerAuthSnapshot,
    runtime: rustok_api::HostRuntimeContext,
}

#[cfg(feature = "embedded-hydration")]
impl AdmittedDocument {
    pub fn new(
        snapshot: rustok_auth_ui::ui::leptos::ServerAuthSnapshot,
        runtime: rustok_api::HostRuntimeContext,
    ) -> Self {
        Self { snapshot, runtime }
    }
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
    let admitted = request.extensions_mut().remove::<AdmittedDocument>();
    let registry = request
        .extensions()
        .get::<rustok_core::ModuleRegistry>()
        .cloned();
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
            if let Some(admitted) = admitted.clone() {
                rustok_auth_ui::ui::leptos::provide_server_auth_snapshot(admitted.snapshot);
                provide_context(admitted.runtime);
                if let Some(registry) = registry.clone() {
                    provide_context(registry);
                }
                // The exact cookie projection has been independently admitted
                // through the existing native HTTP authority. Only the opaque
                // comparison marker is emitted; the protected DOM remains
                // deferred until its separate data/revision handoff is ready.
                let auth = rustok_auth_ui::ui::leptos::provide_auth_context(None);
                if let Some(binding) = auth.document_binding(nonce.as_str()) {
                    provide_context(binding);
                }
            }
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
    let binding = use_context::<rustok_auth_ui::ui::leptos::DocumentAuthBinding>()
        .map(|binding| binding.as_str().to_owned());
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
            <body data-rustok-admin-hydrate=mode data-rustok-admin-document-binding=binding>
                <HydrationApp login_document=login_document locale=locale/>
            </body>
        </html>
    }
}
