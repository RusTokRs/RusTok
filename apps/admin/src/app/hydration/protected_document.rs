//! An explicitly declared prepared Admin document, not a second UI route.
//! The normal App consumes the exact owner read on both sides. No preflight
//! marker authorizes any owner request or bypasses its real permissions.

use leptos::prelude::*;
use rustok_api::{
    document_read::DocumentReadProjection, module_policy::ModuleDocumentPolicyProjection,
};
use rustok_ui_core::{
    UiRouteContext,
    admin_document::{UiAdminDocumentData, UiAdminDocumentRead, UiAdminDocumentSeed},
};
use serde_json::Value;

use crate::{
    Locale,
    app::modules::{AdminPageLookup, lookup_page_for_route_segment},
};

/// First supported embedded profile: an exact registered child path, with
/// no query string. Other routes still use their ordinary fresh client mount.
/// In-app filter and pagination changes use the owner's normal native reads.
fn select_route(
    pathname: &str,
    query: Option<&str>,
    locale: Locale,
    policy: &ModuleDocumentPolicyProjection,
) -> Option<(UiRouteContext, UiAdminDocumentRead)> {
    if query.is_some_and(|query| !query.is_empty()) {
        return None;
    }
    let (segment, subpath) = pathname.strip_prefix("/admin/modules/")?.split_once('/')?;
    let enabled = policy.enabled_module_slugs().iter().cloned().collect();
    let AdminPageLookup::Found(page) = lookup_page_for_route_segment(segment, Some(&enabled))
    else {
        return None;
    };
    let document = page.document?;
    if subpath != document.subpath {
        return None;
    }
    Some((
        UiRouteContext {
            locale: Some(locale.as_str().to_owned()),
            route_segment: Some(segment.to_owned()),
            subpath: Some(subpath.to_owned()),
            ..Default::default()
        },
        document.read,
    ))
}

#[cfg(feature = "embedded-hydration")]
#[derive(Clone)]
pub(super) struct PreparedDocument {
    pub locale: Locale,
    pub auth_binding: String,
    pub read_binding: String,
    pub encoded: String,
    pub seed: UiAdminDocumentSeed,
}

#[cfg(feature = "embedded-hydration")]
pub(super) async fn prepare(
    parts: &axum::http::request::Parts,
    admitted: &super::AdmittedDocument,
    nonce: &rustok_web::CspNonce,
) -> Option<PreparedDocument> {
    use rustok_auth_ui::ui::leptos::{provide_auth_context, provide_server_auth_snapshot};
    let policy = admitted.policy.as_ref()?;
    let locale = Locale::from_effective_locale(
        parts
            .extensions
            .get::<rustok_api::ResolvedRequestLocale>()
            .map(|locale| locale.effective_locale.as_str()),
    );
    let (route, read) = select_route(parts.uri.path(), parts.uri.query(), locale, policy)?;
    // The pre-read uses the real document request Parts and original native
    // authority rather than simulating authorization or reading owner tables.
    // The scoped future retains the owner for Leptos extractors across awaits.
    let owner = Owner::new();
    let (auth_binding, future) = owner.with(|| {
        provide_context(parts.clone());
        provide_context(admitted.runtime.clone());
        provide_context(leptos_axum::ResponseOptions::default());
        if let Some(registry) = parts
            .extensions
            .get::<rustok_core::ModuleRegistry>()
            .cloned()
        {
            provide_context(registry);
        }
        provide_server_auth_snapshot(admitted.snapshot.clone());
        let auth = provide_auth_context(None);
        let binding = auth.document_binding(nonce.as_str())?.as_str().to_owned();
        Some((
            binding,
            ScopedFuture::new(read(route.clone(), nonce.as_str().to_owned())),
        ))
    })?;
    let projection = match future.await {
        Ok(projection) => projection,
        Err(error) => {
            tracing::debug!(
                ?error,
                "Owner document read refused; retain deferred bootstrap"
            );
            return None;
        }
    };
    let read = serde_json::from_value::<DocumentReadProjection<Value>>(projection.clone()).ok()?;
    if !read.matches_initial(read.binding(), read.value()) {
        return None;
    }
    let data = UiAdminDocumentData { route, projection };
    let encoded = serde_json::to_string(&data).ok()?;
    // The outer document authority independently bounds and revalidates the
    // complete HTML response. Avoid duplicating an unbounded page in HTML.
    if encoded.len() > 1024 * 1024 {
        return None;
    }
    Some(PreparedDocument {
        locale,
        auth_binding,
        read_binding: read.binding().to_owned(),
        encoded,
        seed: UiAdminDocumentSeed::for_server_render(data),
    })
}

#[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
mod browser {
    use super::*;
    use crate::app::providers::enabled_modules::InitialDocumentPolicy;
    use rustok_auth_ui::ui::leptos::{
        AuthContext, DocumentAuthHandoff, DocumentAuthHandoffStatus, provide_auth_context,
    };
    use rustok_ui_core::UiCspNonce;
    use std::{cell::RefCell, rc::Rc};
    use wasm_bindgen::JsValue;

    thread_local! {
        // The preflight and the hydrated App are disjoint reactive roots but
        // use the same canonical Auth owner, as in combined Storefront islands.
        static AUTH_ROOT: RefCell<Option<Owner>> = const { RefCell::new(None) };
    }

    #[derive(Clone)]
    struct Bootstrap {
        body: web_sys::HtmlElement,
        nonce: UiCspNonce,
        locale: Locale,
        auth: AuthContext,
        handoff: DocumentAuthHandoff,
        finished: Rc<std::cell::Cell<bool>>,
    }

    impl Bootstrap {
        fn diagnostic(&self, name: &str, value: &str) {
            if self.body.set_attribute(name, value).is_err() {
                tracing::debug!("Protected document diagnostic unavailable");
            }
        }

        fn finish(&self, verified: Option<(ModuleDocumentPolicyProjection, UiAdminDocumentData)>) {
            if self.finished.replace(true) {
                return;
            }
            if let Some((policy, data)) = verified.filter(|_| self.handoff.admission().is_some()) {
                let read = UiAdminDocumentSeed::new(data);
                let consumed = read.clone();
                let modules = InitialDocumentPolicy::new(&policy);
                let auth = self.auth.clone();
                let nonce = self.nonce.clone();
                let locale = self.locale;
                let handle = leptos::mount::hydrate_from(self.body.clone(), move || {
                    provide_context(auth);
                    provide_context(nonce);
                    provide_context(read);
                    provide_context(modules);
                    view! { <super::super::HydrationApp login_document=false protected_document=true locale=locale/> }
                });
                if consumed.was_consumed() && self.handoff.admission().is_some() {
                    handle.forget();
                    self.diagnostic("data-rustok-admin-document-auth", "admitted");
                    self.diagnostic("data-rustok-admin-document-policy", "matched");
                    self.diagnostic("data-rustok-admin-document-read", "matched");
                    self.diagnostic("data-rustok-admin-hydration", "protected");
                    self.diagnostic("data-rustok-admin-hydrated", "true");
                    return;
                }
                // Refuse to retain an app which did not actually consume its
                // owner seed. The bootstrap is still hidden at this point.
                drop(handle);
            }
            // Refusal must not hydrate, restamp, or leave old HTML or
            // serialized owner resources in the visible document. The
            // normal App mounts under the same Auth owner with fresh reads.
            self.handoff.retire();
            self.body.set_inner_html("");
            self.diagnostic("data-rustok-admin-document-auth", "retired");
            self.diagnostic("data-rustok-admin-document-policy", "retired");
            self.diagnostic("data-rustok-admin-document-read", "retired");
            self.diagnostic("data-rustok-admin-hydration", "fresh");
            let auth = self.auth.clone();
            let nonce = self.nonce.clone();
            let locale = self.locale;
            leptos::mount::mount_to_body(move || {
                provide_context(auth);
                provide_context(nonce);
                view! { <super::super::HydrationApp login_document=false locale=locale/> }
            });
            self.diagnostic("data-rustok-admin-mounted", "fresh");
        }

        async fn compare(
            &self,
            data: UiAdminDocumentData,
            policy_marker: String,
            read_marker: String,
        ) -> Option<(ModuleDocumentPolicyProjection, UiAdminDocumentData)> {
            let admission = self.handoff.admission()?;
            let policy = crate::features::modules::transport::document_module_policy_native(
                self.nonce.as_str().to_owned(),
            )
            .await
            .ok()?;
            if self.finished.get()
                || !admission.is_current()
                || !policy.matches_binding(&policy_marker)
            {
                return None;
            }
            let location = web_sys::window()?.location();
            let pathname = location.pathname().ok()?;
            let query = location.search().ok()?;
            let (route, read) = select_route(
                &pathname,
                Some(query.trim_start_matches('?')),
                self.locale,
                &policy,
            )?;
            if data.route != route {
                return None;
            }
            let initial =
                serde_json::from_value::<DocumentReadProjection<Value>>(data.projection.clone())
                    .ok()?;
            if initial.binding() != read_marker {
                return None;
            }
            let fresh = read(route, self.nonce.as_str().to_owned()).await.ok()?;
            let fresh = serde_json::from_value::<DocumentReadProjection<Value>>(fresh).ok()?;
            if self.finished.get()
                || !admission.is_current()
                || location.pathname().ok()? != pathname
                || location.search().ok()? != query
                || !fresh.matches_initial(&read_marker, initial.value())
            {
                return None;
            }
            // Bracket the owner-data comparison with the same uncached
            // policy observation: a lifecycle ABA during the read must also
            // retire the initial document. This remains point-in-time proof,
            // not a transaction fence for future interactive operations.
            let after = crate::features::modules::transport::document_module_policy_native(
                self.nonce.as_str().to_owned(),
            )
            .await
            .ok()?;
            if self.finished.get()
                || !admission.is_current()
                || after != policy
                || location.pathname().ok()? != pathname
                || location.search().ok()? != query
            {
                return None;
            }
            // Use the freshly admitted projection for hydration; its exact
            // serialized value matched the already rendered owner projection.
            Some((
                after,
                UiAdminDocumentData {
                    route: data.route,
                    projection: serde_json::to_value(fresh).ok()?,
                },
            ))
        }
    }

    pub(crate) fn begin(
        body: web_sys::HtmlElement,
        nonce: UiCspNonce,
        locale: Locale,
        marker: Option<String>,
        policy_marker: Option<String>,
    ) -> Result<(), JsValue> {
        // Capture exactly once and remove the data attribute immediately; on
        // failure the retained bootstrap must not keep the old payload.
        let data = body
            .get_attribute("data-rustok-admin-document-data")
            .and_then(|encoded| serde_json::from_str::<UiAdminDocumentData>(&encoded).ok());
        body.remove_attribute("data-rustok-admin-document-data")?;
        let read_marker = body.get_attribute("data-rustok-admin-document-read-binding");
        let _ = any_spawner::Executor::init_wasm_bindgen();
        let owner = Owner::new();
        let bootstrap = owner.with(|| {
            let auth = provide_auth_context(None);
            let handoff = DocumentAuthHandoff::start(
                auth.clone(),
                marker.as_deref().unwrap_or(""),
                nonce.as_str(),
            );
            Bootstrap {
                body,
                nonce,
                locale,
                auth,
                handoff,
                finished: Rc::new(std::cell::Cell::new(false)),
            }
        });
        AUTH_ROOT.with(|slot| *slot.borrow_mut() = Some(owner.clone()));
        let data = Rc::new(RefCell::new(data.zip(policy_marker).zip(read_marker)));
        let started = Rc::new(std::cell::Cell::new(false));
        owner.with(|| {
            let diagnostic = bootstrap.clone();
            Effect::new(move |_| {
                if diagnostic.handoff.status() == DocumentAuthHandoffStatus::Retired
                    && diagnostic.finished.get()
                {
                    diagnostic.diagnostic("data-rustok-admin-document-auth", "retired");
                    diagnostic.diagnostic("data-rustok-admin-document-policy", "retired");
                    diagnostic.diagnostic("data-rustok-admin-document-read", "retired");
                }
            });
            let timeout = bootstrap.clone();
            let timeout_data = data.clone();
            leptos::prelude::set_timeout(
                move || {
                    if !timeout.finished.get() {
                        let _ = timeout_data.borrow_mut().take();
                        timeout.finish(None);
                    }
                },
                std::time::Duration::from_secs(20),
            );
            Effect::new(move |_| {
                if bootstrap.finished.get() || started.get() {
                    return;
                }
                match bootstrap.handoff.status() {
                    DocumentAuthHandoffStatus::Pending => {
                        bootstrap.diagnostic("data-rustok-admin-document-auth", "pending");
                        bootstrap.diagnostic("data-rustok-admin-document-policy", "pending");
                        bootstrap.diagnostic("data-rustok-admin-document-read", "pending");
                    }
                    DocumentAuthHandoffStatus::Retired => {
                        started.set(true);
                        let _ = data.borrow_mut().take();
                        let bootstrap = bootstrap.clone();
                        // A fresh root must not be a child of this reactive
                        // effect's cleanup owner.
                        leptos::task::spawn_local(async move {
                            bootstrap.finish(None);
                        });
                    }
                    DocumentAuthHandoffStatus::Admitted => {
                        started.set(true);
                        let bootstrap = bootstrap.clone();
                        let input = data.borrow_mut().take();
                        leptos::task::spawn_local(async move {
                            let verified = match input {
                                Some(((data, policy), read)) => {
                                    bootstrap.compare(data, policy, read).await
                                }
                                None => None,
                            };
                            bootstrap.finish(verified);
                        });
                    }
                }
            });
        });
        Ok(())
    }
}

#[cfg(all(feature = "hydrate", target_arch = "wasm32"))]
pub(crate) use browser::begin;
