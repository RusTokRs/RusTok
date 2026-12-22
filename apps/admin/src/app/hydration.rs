//! Explicit browser hydration bootstrap for the embedded Admin profile.
//!
//! Guest login and explicitly prepared protected documents render the normal
//! App. Protected HTML stays inert/hidden until independent Auth, policy and
//! owner-data comparison; other routes retain the non-secret deferred shell.
//! A server Auth snapshot is never copied into the browser payload.
use leptos::prelude::*;
use leptos_ui_routing::AdminRouteMount;
use rustok_ui_transport::UiTransportPath;

use crate::{Locale, app::App};
mod protected_document;
#[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
pub(crate) use protected_document::begin as begin_protected_document;

#[derive(Clone, Copy)]
pub struct InitialLocale(pub Locale);

#[component]
pub fn HydrationApp(
    login_document: bool,
    #[prop(default = false)] protected_document: bool,
    locale: Locale,
    #[prop(optional_no_strip)] document_binding: Option<String>,
    #[prop(optional_no_strip)] policy_binding: Option<String>,
) -> impl IntoView {
    provide_context(AdminRouteMount("/admin"));
    provide_context(InitialLocale(locale));
    provide_context(UiTransportPath::NativeServer);

    #[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
    if !login_document
        && !protected_document
        && let Some(marker) = document_binding.as_deref()
    {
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
        observe_document_policy(
            handoff.clone(),
            policy_binding,
            nonce.as_ref().map_or("", |nonce| nonce.as_str()),
        );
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
    let _ = (document_binding, policy_binding);

    let ready = RwSignal::new(login_document || protected_document);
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
        <div data-rustok-admin-bootstrap="true" hidden=move || protected_document && !interactive.get()
            inert=move || (login_document || protected_document) && !interactive.get()>
            <Show when=move || ready.get() fallback=move || {
                let text = crate::i18n::t(Some(locale.as_str()), "app.auth.checking", "Checking your session…");
                view! { <main role="status">{text}</main> }
            }>
                <App />
            </Show>
        </div>
    }
}

/// A fresh point-in-time comparison for the initial document only. The
/// retained projection is usable only with the still-current Auth handoff.
/// A later render/read must additionally establish its own owner freshness.
#[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
#[derive(Clone)]
pub struct DocumentPolicyObservation {
    auth: rustok_auth_ui::ui::leptos::DocumentAuthHandoff,
    matched: RwSignal<Option<rustok_api::module_policy::ModuleDocumentPolicyProjection>>,
}

#[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
impl DocumentPolicyObservation {
    pub fn projection(&self) -> Option<rustok_api::module_policy::ModuleDocumentPolicyProjection> {
        self.auth.admission()?;
        self.matched.try_get().flatten()
    }
}

/// Compare the exact initial Modules owner observation independently after
/// Auth admission. No protected DOM or resource is reused yet. An unavailable
/// or different owner decision permanently retires the initial document,
/// not the user's verified session or normal fresh reads.
#[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
fn observe_document_policy(
    handoff: rustok_auth_ui::ui::leptos::DocumentAuthHandoff,
    marker: Option<String>,
    nonce: &str,
) {
    use crate::features::modules::transport::document_module_policy_native;
    use rustok_auth_ui::ui::leptos::DocumentAuthHandoffStatus;

    let started = RwSignal::new(false);
    let matched = RwSignal::new(None);
    let observation = DocumentPolicyObservation {
        auth: handoff.clone(),
        matched,
    };
    provide_context(observation.clone());
    let nonce = nonce.to_owned();
    Effect::new(move |_| {
        let status = match handoff.status() {
            DocumentAuthHandoffStatus::Pending => "pending",
            DocumentAuthHandoffStatus::Retired => "retired",
            DocumentAuthHandoffStatus::Admitted => {
                if !started.get_untracked() {
                    started.set(true);
                    let handoff = handoff.clone();
                    let marker = marker.clone();
                    let nonce = nonce.clone();
                    // The native browser client supplies its independently
                    // restored bearer. Never submit the document binding as
                    // authentication or ask another Auth provider to restore.
                    leptos::task::spawn_local(async move {
                        let Some(admission) = handoff.admission() else {
                            return;
                        };
                        let observed = match marker.as_deref() {
                            Some(expected) => document_module_policy_native(nonce)
                                .await
                                .ok()
                                .filter(|policy| policy.matches_binding(expected)),
                            None => None,
                        };
                        if let Some(policy) = observed.filter(|_| admission.is_current()) {
                            let _ = matched.try_set(Some(policy));
                        } else {
                            handoff.retire();
                        }
                    });
                }
                if observation.projection().is_some() {
                    "matched"
                } else {
                    "pending"
                }
            }
        };
        if let Some(body) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.body())
            && body
                .set_attribute("data-rustok-admin-document-policy", status)
                .is_err()
        {
            tracing::debug!("Admin document policy diagnostic unavailable");
        }
    });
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
    policy: Option<rustok_api::module_policy::ModuleDocumentPolicyProjection>,
}

#[cfg(feature = "embedded-hydration")]
impl AdmittedDocument {
    pub fn new(
        snapshot: rustok_auth_ui::ui::leptos::ServerAuthSnapshot,
        runtime: rustok_api::HostRuntimeContext,
        policy: Option<rustok_api::module_policy::ModuleDocumentPolicyProjection>,
    ) -> Self {
        Self {
            snapshot,
            runtime,
            policy,
        }
    }
}

#[cfg(feature = "embedded-hydration")]
pub async fn render_document(
    mut request: axum::extract::Request,
    package_dir: String,
) -> axum::response::Response {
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
    let (parts, body) = request.into_parts();
    let prepared = match admitted.as_ref() {
        Some(admitted) if !login_document => {
            protected_document::prepare(&parts, admitted, &nonce).await
        }
        _ => None,
    };
    let request = axum::extract::Request::from_parts(parts, body);
    let render_prepared = prepared.clone();
    let options = LeptosOptions::builder()
        .output_name("rustok-admin")
        .site_pkg_dir(package_dir)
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
                // through the existing native HTTP authority. Release a
                // prepared owner view only under the very same Auth marker
                // and exact policy projection. Other routes stay deferred.
                let auth = rustok_auth_ui::ui::leptos::provide_auth_context(None);
                if let Some(binding) = auth.document_binding(nonce.as_str()) {
                    provide_context(binding.clone());
                    if let Some(policy) = admitted.policy {
                        if let Some(prepared) = render_prepared
                            .clone()
                            .filter(|prepared| prepared.auth_binding == binding.as_str())
                        {
                            provide_context(prepared.seed.clone());
                            provide_context(
                                crate::app::providers::enabled_modules::InitialDocumentPolicy::new(
                                    &policy,
                                ),
                            );
                            provide_context(prepared);
                        }
                        provide_context(policy);
                    }
                }
            }
            if let Some(ui_nonce) = rustok_ui_core::UiCspNonce::new(nonce.as_str()) {
                provide_context(ui_nonce);
            }
        },
        move || hydration_shell(options.clone(), login_document),
    );
    let mut response = render(request).await;
    if prepared
        .as_ref()
        .is_some_and(|prepared| !prepared.seed.was_consumed())
    {
        // This is a host/owner integration refusal, never authority to
        // release prepared data with a different rendered view.
        response = (
            StatusCode::SERVICE_UNAVAILABLE,
            "Prepared Admin document unavailable",
        )
            .into_response();
    }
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
    let prepared = use_context::<protected_document::PreparedDocument>();
    let protected_document = prepared.is_some();
    let locale = prepared
        .as_ref()
        .map_or(Locale::En, |prepared| prepared.locale);
    let mode = if login_document {
        "login"
    } else if protected_document {
        "protected"
    } else {
        "deferred"
    };
    let data = prepared.as_ref().map(|prepared| prepared.encoded.clone());
    let read_binding = prepared.map(|prepared| prepared.read_binding);
    let binding = use_context::<rustok_auth_ui::ui::leptos::DocumentAuthBinding>()
        .map(|binding| binding.as_str().to_owned());
    let policy_binding = use_context::<rustok_api::module_policy::ModuleDocumentPolicyProjection>()
        .map(|policy| policy.binding().to_owned());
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
            <body data-rustok-admin-hydrate=mode data-rustok-admin-document-binding=binding data-rustok-admin-document-policy-binding=policy_binding
                data-rustok-admin-document-read-binding=read_binding data-rustok-admin-document-data=data>
                <HydrationApp login_document=login_document protected_document=protected_document locale=locale/>
            </body>
        </html>
    }
}
