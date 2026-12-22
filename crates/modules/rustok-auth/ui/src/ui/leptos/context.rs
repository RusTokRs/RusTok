use leptos::prelude::*;
#[cfg(target_arch = "wasm32")]
use leptos::task::spawn_local;
#[cfg(target_arch = "wasm32")]
use leptos_use::use_interval_fn;

use super::storage;
use crate::model::{AuthError, AuthSession, AuthUser, ClientAuthScope, ProtectedRouteStatus};
use crate::transport::{self, browser_epoch, now_unix_secs};

pub use browser_epoch::{AUTH_SCOPE_CHANGE_EVENT, AUTH_SCOPE_CHANGE_STORAGE_KEY};

fn provider_id() -> String {
    #[cfg(target_arch = "wasm32")]
    {
        format!("{}-{}", js_sys::Date::now(), js_sys::Math::random())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        String::new()
    }
}

struct ScopeTransition {
    scope: RwSignal<ClientAuthScope>,
    started_scope: ClientAuthScope,
    stamp: browser_epoch::Epoch,
    previously_current: bool,
    projection_epoch: RwSignal<browser_epoch::Epoch>,
    user: RwSignal<Option<AuthUser>>,
    session: RwSignal<Option<AuthSession>>,
    loading: RwSignal<bool>,
    realm: Option<super::realm::RealmTransition>,
    request_tenant: Option<String>,
    source: String,
    identity_change: bool,
    completed: bool,
}

impl ScopeTransition {
    /// Check both before sending and before publishing: an event handler may synchronously
    /// dispose this provider or replace the shared in-document lease.
    fn is_current(&self) -> bool {
        self.scope.try_get_untracked() == Some(self.started_scope)
            && browser_epoch::matches(&self.stamp)
            && self
                .request_tenant
                .as_deref()
                .is_none_or(storage::matches_request_tenant)
            && self.realm.as_ref().is_some_and(|realm| realm.is_current())
    }

    fn complete(mut self, verified: bool) -> bool {
        if !self.is_current() {
            return false;
        }
        let verified_identity = verified
            && self
                .session
                .try_get_untracked()
                .is_some_and(|session| session.is_some())
            && self
                .user
                .try_get_untracked()
                .is_some_and(|user| user.is_some());
        let verified_guest = verified
            && self.session.try_get_untracked() == Some(None)
            && self.user.try_get_untracked() == Some(None);
        let Ok(stamp) = browser_epoch::finish(
            &self.source,
            self.identity_change,
            &self.stamp,
            verified_identity,
            verified_guest,
        ) else {
            return false;
        };
        self.stamp = stamp;
        // The finish stamp is fenced by the browser lock. Same-document
        // listeners have not yet been called; still check the local owner.
        if !self.is_current() {
            return false;
        }
        let released = self.realm.take().is_some_and(|realm| realm.release());
        let saved = released
            && if verified {
                match (
                    self.session.try_get_untracked(),
                    self.user.try_get_untracked(),
                ) {
                    (Some(Some(session)), Some(Some(user))) => {
                        storage::publish_identity(&session, &user, &self.stamp).is_ok()
                    }
                    (Some(None), Some(None)) => {
                        storage::clear_session();
                        true
                    }
                    _ => false,
                }
            } else {
                storage::clear_session();
                true
            };
        // A failed explicit login in a stale tab does not grant permission to
        // subsequently refresh/logout whichever identity another tab installed.
        let epoch_set = if verified && saved || self.previously_current {
            self.projection_epoch
                .try_update(|epoch| *epoch = self.stamp.clone())
                .is_some()
        } else {
            self.projection_epoch.try_get_untracked().is_some()
        };
        let ready = verified && saved && epoch_set && browser_epoch::matches(&self.stamp);
        let mut settled_scope = self.started_scope;
        settled_scope.finish(ready);
        let updated = self.scope.try_update(|scope| {
            if *scope != self.started_scope {
                return false;
            }
            *scope = settled_scope;
            true
        }) == Some(true);
        let loading_set = self
            .loading
            .try_update(|loading| *loading = false)
            .is_some();
        let published = released
            && saved
            && epoch_set
            && updated
            && loading_set
            && (!verified || ready)
            && browser_epoch::notify(&self.source, self.identity_change, &self.stamp).is_ok()
            && self.scope.try_get_untracked() == Some(settled_scope)
            && self
                .request_tenant
                .as_deref()
                .is_none_or(storage::matches_request_tenant)
            && browser_epoch::matches(&self.stamp);
        if !published && browser_epoch::matches(&self.stamp) {
            // Do not leave a ready epoch after failed local publication. The
            // operation has settled, but no peer may use this stamp as evidence.
            storage::clear_session();
            let _ = self.scope.try_update(|scope| scope.set_verified(false));
            if let Err(error) = browser_epoch::publish(&self.source, self.identity_change) {
                tracing::debug!(?error, "failed to fence incomplete auth publication");
            }
        }
        self.completed = true;
        published
    }
}

impl Drop for ScopeTransition {
    fn drop(&mut self) {
        if !self.completed {
            // Dropping a future does not cancel a request or its cookie side effects. Poison
            // the document lease as well as this provider before notifying other consumers.
            let owns_epoch = browser_epoch::matches(&self.stamp)
                && self.realm.as_ref().is_some_and(|realm| realm.is_current());
            if let Some(realm) = self.realm.as_mut() {
                realm.poison();
            }
            let _ = self.scope.try_update(ClientAuthScope::abandon);
            let _ = self.loading.try_update(|loading| *loading = false);
            if owns_epoch {
                // An abandoned transition must not overwrite a newer tab's epoch.
                storage::clear_session();
                if let Err(error) = browser_epoch::publish(&self.source, self.identity_change) {
                    tracing::debug!(?error, "failed to publish abandoned browser auth epoch");
                }
            }
        }
    }
}

fn restore_needs_refresh(session: Option<&AuthSession>, now: i64) -> bool {
    session.is_none_or(|session| session.is_expired(now))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LogoutTarget {
    tenant: String,
    session_id: String,
}

async fn revoke_logout_target(target: LogoutTarget) -> Result<(), AuthError> {
    transport::sign_out_unlocked(target.tenant, Some(target.session_id)).await
}

#[derive(Clone)]
struct LogoutRecovery {
    target: LogoutTarget,
    retry_scope: Option<ClientAuthScope>,
}

fn logout_can_retry(error: &AuthError) -> bool {
    matches!(
        error,
        AuthError::Network | AuthError::Http(408 | 429 | 499 | 500..=599)
    )
}

// Retain the last verified pair privately while another tab rotates its cookie.
// This is not a usable credential projection or an authorization decision.
#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
struct ForeignRefresh {
    session: AuthSession,
    user: AuthUser,
    attempted: browser_epoch::Epoch,
}

#[derive(Clone)]
pub struct AuthContext {
    // The handles stay private too: rebinding a public projection on one clone must not let
    // that clone pair a different session with the provider's verified lifecycle stamp.
    user: ReadSignal<Option<AuthUser>>,
    session: ReadSignal<Option<AuthSession>>,
    is_loading: ReadSignal<bool>,
    error: ReadSignal<Option<String>>,
    user_state: RwSignal<Option<AuthUser>>,
    session_state: RwSignal<Option<AuthSession>>,
    loading_state: RwSignal<bool>,
    error_state: RwSignal<Option<String>>,
    // A definitive renewal denial is evidence for one settled generation only.
    reauthentication_generation: RwSignal<Option<u64>>,
    logout_recovery: RwSignal<Option<LogoutRecovery>>,
    scope: RwSignal<ClientAuthScope>,
    projection_epoch: RwSignal<browser_epoch::Epoch>,
    #[cfg(target_arch = "wasm32")]
    foreign_refresh: RwSignal<Option<ForeignRefresh>>,
    // A foreign logout is presentation-only; never adopt its epoch as a
    // verified guest or grant access to the browser's ambient cookie.
    #[cfg(target_arch = "wasm32")]
    foreign_logout: RwSignal<Option<(String, browser_epoch::Epoch)>>,
    // Immutable mount-time public tenant, never borrowed from a peer after
    // waiting for its cookie operation.
    #[cfg(target_arch = "wasm32")]
    startup_tenant: Option<String>,
    request_tenant: Option<String>,
    source: String,
}

impl AuthContext {
    pub fn new() -> Self {
        Self::for_request_tenant(None)
    }

    fn for_request_tenant(request_tenant: Option<String>) -> Self {
        let binding = request_tenant
            .as_deref()
            .map(storage::bind_request_tenant)
            .transpose();
        let observed_epoch = browser_epoch::read().unwrap_or_default();
        let (mut session, mut user) = storage::load_identity();
        if binding.is_err() || !browser_epoch::matches(&observed_epoch) {
            session = None;
            user = None;
        }
        let mut scope = ClientAuthScope::new(!cfg!(target_arch = "wasm32"));
        if binding.is_err() {
            // A refused host binding cannot be recovered by a later credential action.
            scope.abandon();
        }
        #[cfg(target_arch = "wasm32")]
        let startup_tenant = if binding.is_ok()
            && session.is_none()
            && user.is_none()
            && browser_epoch::matches(&observed_epoch)
        {
            storage::get_tenant()
        } else {
            None
        };
        let user = RwSignal::new(user);
        let session = RwSignal::new(session);
        let is_loading = RwSignal::new(cfg!(target_arch = "wasm32") && binding.is_ok());
        let error = RwSignal::new(binding.err().map(|error| error.to_string()));

        Self {
            user: user.read_only(),
            session: session.read_only(),
            is_loading: is_loading.read_only(),
            error: error.read_only(),
            user_state: user,
            session_state: session,
            loading_state: is_loading,
            error_state: error,
            reauthentication_generation: RwSignal::new(None),
            logout_recovery: RwSignal::new(None),
            scope: RwSignal::new(scope),
            projection_epoch: RwSignal::new(observed_epoch),
            #[cfg(target_arch = "wasm32")]
            foreign_refresh: RwSignal::new(None),
            #[cfg(target_arch = "wasm32")]
            foreign_logout: RwSignal::new(None),
            #[cfg(target_arch = "wasm32")]
            startup_tenant,
            request_tenant,
            source: provider_id(),
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn install_epoch_listeners(&self) -> bool {
        use leptos::wasm_bindgen::{JsCast, closure::Closure};
        let Some(window) = web_sys::window() else {
            return false;
        };
        let auth = self.clone();
        let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |event: web_sys::Event| {
            // Unrelated localStorage writes are not Auth transitions.
            if let Some(event) = event.dyn_ref::<web_sys::StorageEvent>()
                && event.key().is_some_and(|key| {
                    key != AUTH_SCOPE_CHANGE_STORAGE_KEY && key != crate::core::ADMIN_TENANT_KEY
                })
            {
                return;
            }
            // Read the current storage value, not an asynchronously delivered
            // event payload. Ignore this provider's own start/end notifications
            // only while its tenant binding is still valid.
            let current = browser_epoch::read();
            let own = current
                .as_ref()
                .ok()
                .and_then(|epoch| epoch.as_deref())
                .is_some_and(|stamp| {
                    stamp
                        .split_once(':')
                        .is_some_and(|(source, _)| source == auth.source)
                });
            // Only ignore our synchronous transition notification. A later
            // storage/focus/pageshow event can expose a changed public tenant
            // even if the last epoch was written by this very provider.
            if (own && event.type_() == AUTH_SCOPE_CHANGE_EVENT && auth.request_tenant_is_current())
                || auth.epoch_is_current()
            {
                return;
            }
            auth.observe_foreign_epoch(current);
        });
        let names = [AUTH_SCOPE_CHANGE_EVENT, "storage", "pageshow", "focus"];
        let mut installed = Vec::new();
        for name in names {
            if window
                .add_event_listener_with_callback(name, listener.as_ref().unchecked_ref())
                .is_err()
            {
                for name in installed {
                    if let Err(error) = window.remove_event_listener_with_callback(
                        name,
                        listener.as_ref().unchecked_ref(),
                    ) {
                        tracing::debug!(
                            ?error,
                            event = name,
                            "failed to roll back auth event listener registration"
                        );
                    }
                }
                return false;
            }
            installed.push(name);
        }
        let registration = send_wrapper::SendWrapper::new((window, installed, listener));
        on_cleanup(move || {
            let (window, names, listener) = &*registration;
            for name in names {
                if let Err(error) = window
                    .remove_event_listener_with_callback(name, listener.as_ref().unchecked_ref())
                {
                    tracing::debug!(
                        ?error,
                        event = name,
                        "failed to remove auth event listener during cleanup"
                    );
                }
            }
        });
        true
    }

    #[cfg(target_arch = "wasm32")]
    fn cold_start_is_current(&self) -> bool {
        self.scope
            .try_get_untracked()
            .is_some_and(|scope| scope.generation == 0 && !scope.is_ready() && !scope.is_pending())
            && self.is_loading.try_get_untracked() == Some(true)
            && self.session.try_get_untracked() == Some(None)
            && self.user.try_get_untracked() == Some(None)
            && self.request_tenant_is_current()
            && self
                .startup_tenant
                .as_deref()
                .is_some_and(storage::matches_request_tenant)
    }

    #[cfg(target_arch = "wasm32")]
    async fn restore_cold_start(&self) -> Result<(), AuthError> {
        if !self.cold_start_is_current() {
            return Err(AuthError::Http(409));
        }
        let initial_epoch = self
            .projection_epoch
            .try_get_untracked()
            .ok_or(AuthError::Network)?;
        let auth = self.clone();
        transport::browser_lock::with_cold_cookie_lock(initial_epoch.clone(), async move {
            let current = browser_epoch::read()?;
            if !auth.cold_start_is_current()
                || !browser_epoch::cold_admission(&initial_epoch, &current, false)
                || auth.projection_epoch.try_get_untracked().as_ref() != Some(&initial_epoch)
            {
                return Err(AuthError::Http(409));
            }
            // Rebase only the unverified mount. This is not adoption of
            // another tab's identity, and never authorizes a queued command.
            auth.projection_epoch
                .try_update(|slot| *slot = current)
                .ok_or(AuthError::Network)?;
            if !auth.cold_start_is_current() || !auth.epoch_is_current() {
                return Err(AuthError::Http(409));
            }
            let tenant = auth.startup_tenant.clone().ok_or(AuthError::Http(409))?;
            auth.refresh_session_for_tenant_locked(Some(tenant)).await
        })
        .await
    }

    #[cfg(target_arch = "wasm32")]
    fn observe_foreign_epoch(&self, observed: Result<browser_epoch::Epoch, AuthError>) {
        if self.cold_start_is_current()
            && observed.as_ref().is_ok_and(|current| {
                self.projection_epoch
                    .try_get_untracked()
                    .is_some_and(|initial| browser_epoch::cold_admission(&initial, current, true))
            })
        {
            // The mount's one queued restore owns loading and admission.
            // Do not adopt the notification or launch a second restore.
            return;
        }
        let eligible = |epoch: &browser_epoch::Epoch| {
            self.projection_epoch
                .try_get_untracked()
                .is_some_and(|previous| browser_epoch::same_refresh_chain(&previous, epoch))
                && self.request_tenant_is_current()
                && !self.logout_is_unconfirmed()
                && self
                    .foreign_refresh
                    .try_get_untracked()
                    .is_some_and(|recovery| {
                        recovery.is_none_or(|recovery| {
                            storage::matches_request_tenant(&recovery.session.tenant)
                        })
                    })
                && self
                    .scope
                    .try_get_untracked()
                    .is_some_and(|scope| !scope.is_pending() && scope.generation < u64::MAX - 1)
        };
        let Ok(epoch) = observed else {
            let _ = self.foreign_refresh.try_update(|slot| *slot = None);
            let _ = self.foreign_logout.try_update(|slot| *slot = None);
            self.invalidate_foreign_projection();
            return;
        };
        if self.observe_foreign_logout(&epoch) {
            return;
        }
        let _ = self.foreign_logout.try_update(|slot| *slot = None);
        if !eligible(&epoch) {
            let _ = self.foreign_refresh.try_update(|slot| *slot = None);
            self.invalidate_foreign_projection();
            return;
        }

        if self
            .foreign_refresh
            .try_get_untracked()
            .is_some_and(|slot| slot.is_none())
        {
            let previous = self
                .scope
                .try_get_untracked()
                .filter(|scope| scope.is_ready())
                .and_then(|_| self.session.try_get_untracked().flatten())
                .zip(self.user.try_get_untracked().flatten())
                .filter(|(session, _)| {
                    storage::matches_request_tenant(&session.tenant)
                        && crate::core::session_id_from_access_token(&session.token)
                            .is_some_and(|id| crate::core::canonical_session_id(&id))
                });
            let Some((session, user)) = previous else {
                self.invalidate_foreign_projection();
                return;
            };
            if self
                .foreign_refresh
                .try_update(|slot| {
                    *slot = Some(ForeignRefresh {
                        session,
                        user,
                        attempted: None,
                    });
                })
                .is_none()
            {
                return;
            }
            self.invalidate_foreign_projection();
        }

        // Never make a request for a start notification. Read the actual
        // settled epoch, not the asynchronously delivered event payload.
        if !browser_epoch::is_settled(&epoch) {
            return;
        }
        let Some(scope) = self.scope.try_get_untracked() else {
            return;
        };
        let scheduled = self.foreign_refresh.try_update(|slot| {
            let Some(recovery) = slot else {
                return false;
            };
            if recovery.attempted == epoch {
                return false;
            }
            recovery.attempted = epoch.clone();
            true
        });
        if scheduled != Some(true) {
            return;
        }
        let auth = self.clone();
        spawn_local(async move {
            if let Err(error) = auth.reconcile_foreign_refresh(scope, epoch.clone()).await {
                // Transient observation failures may be retried on the next
                // focus/pageshow. Never replay a definitive refusal or a
                // superseded recovery against a different browser epoch.
                if matches!(
                    error,
                    AuthError::Network | AuthError::Http(408 | 429 | 499 | 500..=599)
                ) && auth.foreign_refresh_is_current(scope, &epoch)
                {
                    let _ = auth.foreign_refresh.try_update(|slot| {
                        if let Some(recovery) = slot {
                            recovery.attempted = None;
                        }
                    });
                }
                tracing::debug!(?error, "foreign auth refresh remains unconfirmed");
            }
        });
    }

    #[cfg(target_arch = "wasm32")]
    fn observe_foreign_logout(&self, epoch: &browser_epoch::Epoch) -> bool {
        if !self
            .projection_epoch
            .try_get_untracked()
            .is_some_and(|previous| browser_epoch::same_logout_chain(&previous, epoch))
            || !self.request_tenant_is_current()
            || self.logout_is_unconfirmed()
            || self
                .scope
                .try_get_untracked()
                .is_none_or(|scope| scope.is_pending() || scope.generation == u64::MAX)
        {
            return false;
        }
        let tenant = self
            .foreign_logout
            .try_get_untracked()
            .flatten()
            .map(|(tenant, _)| tenant)
            .or_else(|| {
                self.foreign_refresh
                    .try_get_untracked()
                    .flatten()
                    .map(|recovery| recovery.session.tenant)
            })
            .or_else(|| {
                self.scope
                    .try_get_untracked()
                    .filter(|scope| scope.is_ready())?;
                let session = self.session.try_get_untracked().flatten()?;
                self.user.try_get_untracked().flatten()?;
                crate::core::session_id_from_access_token(&session.token)
                    .filter(|id| crate::core::canonical_session_id(id))?;
                Some(session.tenant)
            });
        let Some(tenant) = tenant.filter(|tenant| storage::matches_request_tenant(tenant)) else {
            return false;
        };
        let _ = self.foreign_refresh.try_update(|slot| *slot = None);
        self.invalidate_foreign_projection();
        let confirmation = if browser_epoch::is_signed_out(epoch) {
            epoch.clone()
        } else {
            None
        };
        let next = Some((tenant, confirmation));
        if self.foreign_logout.try_get_untracked().as_ref() != Some(&next) {
            let _ = self.foreign_logout.try_update(|slot| *slot = next);
        }
        true
    }

    #[cfg(target_arch = "wasm32")]
    fn foreign_refresh_is_current(
        &self,
        scope: ClientAuthScope,
        epoch: &browser_epoch::Epoch,
    ) -> bool {
        self.scope.try_get_untracked() == Some(scope)
            && !scope.is_pending()
            && !scope.is_ready()
            && scope.generation < u64::MAX - 1
            && self.request_tenant_is_current()
            && !self.logout_is_unconfirmed()
            && browser_epoch::matches(epoch)
            && self
                .projection_epoch
                .try_get_untracked()
                .is_some_and(|previous| browser_epoch::same_refresh_chain(&previous, epoch))
            && self
                .foreign_refresh
                .try_get_untracked()
                .flatten()
                .is_some_and(|recovery| {
                    &recovery.attempted == epoch
                        && storage::matches_request_tenant(&recovery.session.tenant)
                })
    }

    #[cfg(target_arch = "wasm32")]
    async fn reconcile_foreign_refresh(
        &self,
        scope: ClientAuthScope,
        epoch: browser_epoch::Epoch,
    ) -> Result<(), AuthError> {
        if !self.foreign_refresh_is_current(scope, &epoch) {
            return Err(AuthError::Http(409));
        }
        let auth = self.clone();
        transport::browser_lock::with_cookie_lock(async move {
            if !auth.foreign_refresh_is_current(scope, &epoch) {
                return Err(AuthError::Http(409));
            }
            let previous = auth
                .foreign_refresh
                .try_get_untracked()
                .flatten()
                .ok_or(AuthError::Http(409))?;

            // Another root in this WASM may already own a newer verified
            // pair. Never overwrite it with an older token or another actor.
            let (session, user) = match storage::load_identity() {
                (Some(session), Some(user))
                    if refresh_matches_identity(
                        Some(&previous.session),
                        Some(&previous.user),
                        &session,
                        &user,
                    ) =>
                {
                    (session, user)
                }
                (None, None) => (previous.session.clone(), previous.user.clone()),
                _ => return Err(AuthError::Http(409)),
            };
            // For a still usable access token, observe the server without
            // rotating again. Otherwise two tabs would refresh each other
            // indefinitely. The epoch is a fence, never authentication.
            let needs_lineage_proof = auth
                .projection_epoch
                .try_get_untracked()
                .is_none_or(|old| browser_epoch::discovery_changed(&old, &epoch));
            let observation = if needs_lineage_proof || session.is_expired(now_unix_secs()) {
                None
            } else {
                Some(
                    transport::fetch_current_user(session.token.clone(), session.tenant.clone())
                        .await,
                )
            };
            if !auth.foreign_refresh_is_current(scope, &epoch)
                || observation.as_ref().is_some_and(|result| {
                    matches!(result, Ok(Some(observed)) if observed.id != previous.user.id)
                })
            {
                return Err(AuthError::Http(409));
            }
            if needs_lineage_proof || session.is_expired(now_unix_secs()) {
                // A cold discovery did not know the previous session ID.
                // Only a refresh with our exact expected lineage can prove
                // that the cookie still belongs to us. A sleeping tab also
                // needs an actual rotation. Install only an
                // unverified, exact-lineage input to the normal locked path.
                // No ambient-cookie recovery without the expected session ID.
                if auth
                    .session_state
                    .try_update(|slot| *slot = Some(session))
                    .is_none()
                    || auth
                        .user_state
                        .try_update(|slot| *slot = Some(user))
                        .is_none()
                    || auth
                        .projection_epoch
                        .try_update(|slot| *slot = epoch.clone())
                        .is_none()
                    || auth
                        .foreign_refresh
                        .try_update(|slot| *slot = None)
                        .is_none()
                {
                    return Err(AuthError::Network);
                }
                return auth.refresh_session_locked().await;
            }

            let mut observed = observation
                .ok_or(AuthError::Http(409))??
                .ok_or(AuthError::Unauthorized)?;
            // Current-user transports do not expose the verification flag;
            // only fresh credentials may lift that restriction.
            observed.email_verification_required |=
                user.email_verification_required || previous.user.email_verification_required;
            if !auth.foreign_refresh_is_current(scope, &epoch)
                || session.is_expired(now_unix_secs())
                || !refresh_matches_identity(
                    Some(&previous.session),
                    Some(&previous.user),
                    &session,
                    &observed,
                )
            {
                return Err(AuthError::Http(409));
            }
            storage::publish_identity(&session, &observed, &epoch)?;
            if auth
                .session_state
                .try_update(|slot| *slot = Some(session))
                .is_none()
                || auth
                    .user_state
                    .try_update(|slot| *slot = Some(observed))
                    .is_none()
                || auth.error_state.try_update(|slot| *slot = None).is_none()
                || auth
                    .foreign_refresh
                    .try_update(|slot| *slot = None)
                    .is_none()
                || auth
                    .projection_epoch
                    .try_update(|slot| *slot = epoch.clone())
                    .is_none()
                || !browser_epoch::matches(&epoch)
                || !auth.request_tenant_is_current()
                || auth.scope.try_get_untracked() != Some(scope)
            {
                return Err(AuthError::Network);
            }
            auth.scope
                .try_update(|scope| scope.set_verified(true))
                .ok_or(AuthError::Network)?;
            Ok(())
        })
        .await
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    fn invalidate_foreign_projection(&self) {
        let error = AuthError::Http(409).to_string();
        // The same foreign epoch can arrive through custom, storage, focus
        // and pageshow notifications. Invalidate once, without adopting it.
        if self
            .scope
            .try_get_untracked()
            .is_some_and(|scope| !scope.is_ready())
            && self.user.try_get_untracked() == Some(None)
            && self.session.try_get_untracked() == Some(None)
            && self.is_loading.try_get_untracked() == Some(false)
            && self
                .logout_recovery
                .try_get_untracked()
                .is_some_and(|slot| slot.is_none())
            && self.error.try_get_untracked().flatten().as_deref() == Some(error.as_str())
        {
            return;
        }
        let _ = self.scope.try_update(|scope| scope.set_verified(false));
        let _ = self.user_state.try_update(|user| *user = None);
        let _ = self.session_state.try_update(|session| *session = None);
        // A foreign transition retires the original logout target. Never
        // keep a retry action (or its feedback) alive for a replaced account.
        let _ = self.logout_recovery.try_update(|slot| *slot = None);
        let _ = self
            .reauthentication_generation
            .try_update(|slot| *slot = None);
        let _ = self.loading_state.try_update(|loading| *loading = false);
        let _ = self.error_state.try_update(|slot| *slot = Some(error));
    }

    fn can_reuse_for_tenant(&self, tenant: Option<&str>) -> bool {
        tenant.is_none() || self.request_tenant.as_deref() == tenant
    }

    /// Read-only handles are created with the provider's owner and remain stable across clones.
    pub fn user(&self) -> ReadSignal<Option<AuthUser>> {
        self.user
    }

    pub fn session(&self) -> ReadSignal<Option<AuthSession>> {
        self.session
    }

    pub fn is_loading(&self) -> ReadSignal<bool> {
        self.is_loading
    }

    pub fn error(&self) -> ReadSignal<Option<String>> {
        self.error
    }

    /// Tracked, credential-free scope stamp. Consumers must still authorize server-side.
    pub fn client_scope(&self) -> ClientAuthScope {
        let mut scope = self
            .scope
            .try_get()
            .unwrap_or_else(|| ClientAuthScope::new(false));
        if !self
            .projection_epoch
            .try_get()
            .is_some_and(|epoch| browser_epoch::matches(&epoch))
            || !self.request_tenant_is_current()
            || !self.projection_tenant_matches(self.session.try_get())
        {
            scope.set_verified(false);
        }
        scope
    }

    /// Untracked version for checking an asynchronous operation before publishing its result.
    pub fn client_scope_untracked(&self) -> ClientAuthScope {
        let mut scope = self
            .scope
            .try_get_untracked()
            .unwrap_or_else(|| ClientAuthScope::new(false));
        if !self.epoch_is_current() {
            scope.set_verified(false);
        }
        scope
    }

    /// Reconcile only the display name returned by Auth's account-name mutation.
    /// The receipt cannot replace credentials, email, roles, or permissions.
    pub fn accept_account_name(
        &self,
        expected_scope: ClientAuthScope,
        actor_id: &str,
        name: Option<String>,
    ) -> bool {
        self.update_account_projection(expected_scope, actor_id, |user| user.name = name)
    }

    /// Re-read Auth's account after a confirmed mailbox change. Do not start a
    /// cookie transition or transplant identity fields from a challenge receipt.
    pub async fn reconcile_account_email(
        &self,
        expected_scope: ClientAuthScope,
        actor_id: &str,
        confirmed_email: &str,
    ) -> bool {
        self.observe_account_email(expected_scope, actor_id, Some(confirmed_email))
            .await
    }

    /// Reconcile a lost confirmation receipt without claiming the mutation
    /// succeeded. Only the current verified actor's observed mailbox is used.
    pub async fn refresh_account_email(
        &self,
        expected_scope: ClientAuthScope,
        actor_id: &str,
    ) -> bool {
        self.observe_account_email(expected_scope, actor_id, None)
            .await
    }

    async fn observe_account_email(
        &self,
        expected_scope: ClientAuthScope,
        actor_id: &str,
        confirmed_email: Option<&str>,
    ) -> bool {
        let Some((session, _, _)) = self.account_projection(expected_scope, actor_id) else {
            return false;
        };
        if !storage::matches_request_tenant(&session.tenant) {
            return false;
        }
        let Ok(Some(user)) =
            transport::fetch_current_user(session.token.clone(), session.tenant.clone()).await
        else {
            return false;
        };
        if !mailbox_observation_matches(&user, actor_id, confirmed_email)
            || !storage::matches_request_tenant(&session.tenant)
            || self
                .account_projection(expected_scope, actor_id)
                .is_none_or(|(current, _, _)| current != session)
        {
            return false;
        }
        self.update_account_projection(expected_scope, actor_id, |current| {
            current.email = user.email
        })
    }

    fn account_projection(
        &self,
        expected_scope: ClientAuthScope,
        actor_id: &str,
    ) -> Option<(AuthSession, AuthUser, browser_epoch::Epoch)> {
        if !expected_scope.is_ready() || self.client_scope_untracked() != expected_scope {
            return None;
        }
        let session = self.session.try_get_untracked().flatten()?;
        let user = self.user.try_get_untracked().flatten()?;
        let epoch = self.projection_epoch.try_get_untracked()?;
        (!session.is_expired(now_unix_secs())
            && !user.email_verification_required
            && user.id == actor_id)
            .then_some((session, user, epoch))
    }

    fn update_account_projection(
        &self,
        expected_scope: ClientAuthScope,
        actor_id: &str,
        update: impl FnOnce(&mut AuthUser),
    ) -> bool {
        let Some((session, user, epoch)) = self.account_projection(expected_scope, actor_id) else {
            return false;
        };
        let mut updated = user.clone();
        update(&mut updated);
        if !storage::replace_projected_user(&session, &user, &updated, &epoch) {
            return false;
        }
        self.user_state
            .try_update(|slot| *slot = Some(updated))
            .is_some()
    }

    pub fn scope_source(&self) -> &str {
        &self.source
    }

    fn request_tenant_is_current(&self) -> bool {
        self.request_tenant
            .as_deref()
            .is_none_or(storage::matches_request_tenant)
    }

    fn check_credential_tenant(&self, tenant: &str) -> Result<(), AuthError> {
        if self
            .request_tenant
            .as_deref()
            .is_some_and(|bound| bound != tenant)
        {
            return Err(AuthError::Unauthorized);
        }
        Ok(())
    }

    fn projection_tenant_matches(&self, session: Option<Option<AuthSession>>) -> bool {
        // The Admin provider may not have a fixed host tenant. Its observed
        // identity still belongs to exactly one tenant; never treat a changed
        // public tenant key as an unrelated storage event.
        session.is_some_and(|session| {
            session.is_none_or(|session| storage::matches_request_tenant(&session.tenant))
        })
    }

    fn epoch_is_current(&self) -> bool {
        self.projection_epoch
            .try_get_untracked()
            .is_some_and(|epoch| browser_epoch::matches(&epoch))
            && self.request_tenant_is_current()
            && self.projection_tenant_matches(self.session.try_get_untracked())
    }

    /// Hold the origin-wide lock across admission, network and publication.
    /// Explicit sign-in/up can recover a stale document, but logout, renewal
    /// and current-user revalidation must never adopt another tab's identity.
    async fn with_provider_lock<T: 'static>(
        &self,
        require_current: bool,
        operation: impl std::future::Future<Output = Result<T, AuthError>> + 'static,
    ) -> Result<T, AuthError> {
        #[cfg(target_arch = "wasm32")]
        {
            let auth = self.clone();
            let scope = auth.scope.try_get_untracked().ok_or(AuthError::Network)?;
            if scope.is_pending() || (require_current && !auth.epoch_is_current()) {
                return Err(AuthError::Http(409));
            }
            transport::browser_lock::with_cookie_lock(async move {
                if auth.scope.try_get_untracked() != Some(scope)
                    || (require_current && !auth.epoch_is_current())
                {
                    return Err(AuthError::Http(409));
                }
                operation.await
            })
            .await
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = require_current;
            operation.await
        }
    }

    fn begin_scope_transition(&self, identity_change: bool) -> Result<ScopeTransition, AuthError> {
        self.begin_transition(identity_change, false, false)
    }

    fn begin_transition(
        &self,
        identity_change: bool,
        logout: bool,
        cold: bool,
    ) -> Result<ScopeTransition, AuthError> {
        if !self.request_tenant_is_current() {
            return Err(AuthError::Unauthorized);
        }
        let previously_current = self.epoch_is_current();
        let preserve = if previously_current
            && (cold
                || (self
                    .session
                    .try_get_untracked()
                    .flatten()
                    .is_some_and(|session| {
                        crate::core::session_id_from_access_token(&session.token)
                            .is_some_and(|id| crate::core::canonical_session_id(&id))
                    })
                    && self
                        .user
                        .try_get_untracked()
                        .is_some_and(|user| user.is_some())))
        {
            self.projection_epoch.try_get_untracked()
        } else {
            None
        };
        let started = self
            .scope
            .try_update(ClientAuthScope::begin)
            .ok_or(AuthError::Network)?;
        if !started {
            return Err(AuthError::Http(409));
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = self.foreign_refresh.try_update(|slot| *slot = None);
            let _ = self.foreign_logout.try_update(|slot| *slot = None);
        }
        let Some(started_scope) = self.scope.try_get_untracked() else {
            return Err(AuthError::Network);
        };
        let realm = match super::realm::RealmTransition::acquire(&self.source) {
            Ok(realm) => realm,
            Err(error) => {
                self.scope.update(|scope| {
                    if *scope == started_scope {
                        scope.finish(false);
                    } else {
                        scope.abandon();
                    }
                });
                return Err(error);
            }
        };
        if identity_change && !logout {
            // An explicit login/register retires the old account before
            // publishing its start event. A failed switch is not permission
            // to silently renew the former actor or retry its logout.
            if self.user_state.try_update(|slot| *slot = None).is_none()
                || self.session_state.try_update(|slot| *slot = None).is_none()
                || self
                    .logout_recovery
                    .try_update(|slot| *slot = None)
                    .is_none()
                || self
                    .reauthentication_generation
                    .try_update(|slot| *slot = None)
                    .is_none()
            {
                let _ = self.scope.try_update(ClientAuthScope::abandon);
                return Err(AuthError::Network);
            }
        }
        let stamp = match browser_epoch::begin(
            &self.source,
            identity_change,
            preserve.as_ref(),
            logout,
            cold,
        ) {
            Ok(stamp) => stamp,
            Err(error) => {
                // No request has started. A listener may have disposed the owner.
                let _ = realm.release();
                let _ = self.scope.try_update(|scope| {
                    if *scope == started_scope {
                        scope.finish(false);
                    } else {
                        scope.abandon();
                    }
                });
                return Err(error);
            }
        };
        // Start notification invalidates shared memory before any new I/O.
        storage::clear_session();
        let _ = self.loading_state.try_update(|loading| *loading = true);
        Ok(ScopeTransition {
            scope: self.scope,
            started_scope,
            stamp,
            previously_current,
            projection_epoch: self.projection_epoch,
            user: self.user_state,
            session: self.session_state,
            loading: self.loading_state,
            realm: Some(realm),
            request_tenant: self.request_tenant.clone(),
            source: self.source.clone(),
            identity_change,
            completed: false,
        })
    }

    pub async fn sign_in(
        &self,
        email: String,
        password: String,
        tenant: String,
    ) -> Result<(), AuthError> {
        let auth = self.clone();
        self.with_provider_lock(false, async move {
            auth.sign_in_locked(email, password, tenant).await
        })
        .await
    }

    async fn sign_in_locked(
        &self,
        email: String,
        password: String,
        tenant: String,
    ) -> Result<(), AuthError> {
        self.check_credential_tenant(&tenant)?;
        let transition = self.begin_scope_transition(true)?;
        self.error_state.set(None);
        if !transition.is_current() {
            return Err(AuthError::Network);
        }
        let result = transport::sign_in_unlocked(email, password, tenant.clone()).await;
        if !transition.is_current() {
            return Err(AuthError::Network);
        }

        match result {
            Ok((user, session)) => {
                if session.tenant != tenant
                    || !refresh_matches_identity(None, None, &session, &user)
                {
                    let error = AuthError::Http(409);
                    self.error_state.set(Some(error.to_string()));
                    // A malformed or foreign receipt cannot verify a scope.
                    return if transition.complete(false) {
                        Err(error)
                    } else {
                        Err(AuthError::Network)
                    };
                }
                self.user_state.set(Some(user));
                self.session_state.set(Some(session));
                if transition.complete(true) {
                    self.logout_recovery.set(None);
                    Ok(())
                } else {
                    Err(AuthError::Network)
                }
            }
            Err(e) => {
                self.error_state.set(Some(e.to_string()));
                if transition.complete(false) {
                    Err(e)
                } else {
                    Err(AuthError::Network)
                }
            }
        }
    }

    pub async fn sign_up(
        &self,
        email: String,
        password: String,
        name: Option<String>,
        tenant: String,
    ) -> Result<(), AuthError> {
        let auth = self.clone();
        self.with_provider_lock(false, async move {
            auth.sign_up_locked(email, password, name, tenant).await
        })
        .await
    }

    async fn sign_up_locked(
        &self,
        email: String,
        password: String,
        name: Option<String>,
        tenant: String,
    ) -> Result<(), AuthError> {
        self.check_credential_tenant(&tenant)?;
        let transition = self.begin_scope_transition(true)?;
        self.error_state.set(None);
        if !transition.is_current() {
            return Err(AuthError::Network);
        }
        let result = transport::sign_up_unlocked(email, password, name, tenant.clone()).await;
        if !transition.is_current() {
            return Err(AuthError::Network);
        }

        match result {
            Ok((user, session)) => {
                if session.tenant != tenant
                    || !refresh_matches_identity(None, None, &session, &user)
                {
                    let error = AuthError::Http(409);
                    self.error_state.set(Some(error.to_string()));
                    // A malformed or foreign receipt cannot verify a scope.
                    return if transition.complete(false) {
                        Err(error)
                    } else {
                        Err(AuthError::Network)
                    };
                }
                self.user_state.set(Some(user));
                self.session_state.set(Some(session));
                if transition.complete(true) {
                    self.logout_recovery.set(None);
                    Ok(())
                } else {
                    Err(AuthError::Network)
                }
            }
            Err(e) => {
                self.error_state.set(Some(e.to_string()));
                if transition.complete(false) {
                    Err(e)
                } else {
                    Err(AuthError::Network)
                }
            }
        }
    }

    pub async fn sign_out(&self, scope: ClientAuthScope) -> Result<(), AuthError> {
        let auth = self.clone();
        self.with_provider_lock(true, async move {
            if !scope.is_ready()
                || auth.client_scope_untracked() != scope
                || auth.logout_is_unconfirmed()
            {
                return Err(AuthError::Http(409));
            }
            let target = auth.observed_logout_target()?;
            auth.sign_out_with(target, revoke_logout_target).await
        })
        .await
    }

    /// Retry the same explicit logout, never whichever identity the browser
    /// might now hold. The route captures this scope when offering the action.
    pub async fn retry_sign_out(&self, scope: ClientAuthScope) -> Result<(), AuthError> {
        let auth = self.clone();
        self.with_provider_lock(true, async move {
            let target = auth.logout_retry_target(scope)?;
            auth.sign_out_with(target, revoke_logout_target).await
        })
        .await
    }

    fn logout_is_unconfirmed(&self) -> bool {
        self.logout_recovery.try_get_untracked().flatten().is_some()
    }

    fn observed_logout_target(&self) -> Result<LogoutTarget, AuthError> {
        let session = self
            .session
            .try_get_untracked()
            .flatten()
            .ok_or(AuthError::Unauthorized)?;
        let session_id = self.expected_session_id()?.ok_or(AuthError::Unauthorized)?;
        Ok(LogoutTarget {
            tenant: session.tenant,
            session_id,
        })
    }

    fn logout_retry_target(&self, scope: ClientAuthScope) -> Result<LogoutTarget, AuthError> {
        let Some(recovery) = self.logout_recovery.try_get_untracked().flatten() else {
            return Err(AuthError::Http(409));
        };
        if recovery.retry_scope != Some(scope)
            || self.client_scope_untracked() != scope
            || self.observed_logout_target()? != recovery.target
        {
            return Err(AuthError::Http(409));
        }
        Ok(recovery.target)
    }

    async fn sign_out_with<F, Fut>(&self, target: LogoutTarget, revoke: F) -> Result<(), AuthError>
    where
        F: FnOnce(LogoutTarget) -> Fut,
        Fut: std::future::Future<Output = Result<(), AuthError>>,
    {
        let transition = self.begin_transition(true, true, false)?;
        let finished_generation = transition.started_scope.generation.checked_add(1);
        if !transition.is_current() {
            return Err(AuthError::Network);
        }

        // Record intent on the provider before dispatch. The protected menu
        // is removed while pending and cannot own recovery state or feedback.
        self.error_state.set(None);
        self.logout_recovery.set(Some(LogoutRecovery {
            target: target.clone(),
            retry_scope: None,
        }));
        if !transition.is_current() {
            return Err(AuthError::Network);
        }
        let result = revoke(target.clone()).await;
        if !transition.is_current() {
            // A dropped request may already have reached the owner. Never
            // clear a replacement identity or enable its logout on retry.
            return Err(AuthError::Network);
        }

        match &result {
            Ok(()) => {
                if self.user_state.try_update(|user| *user = None).is_none()
                    || self
                        .session_state
                        .try_update(|session| *session = None)
                        .is_none()
                {
                    return Err(AuthError::Network);
                }
            }
            Err(error) => {
                self.error_state.set(Some(error.to_string()));
            }
        }
        if !transition.complete(result.is_ok()) {
            return Err(AuthError::Network);
        }

        match &result {
            Ok(()) => self.logout_recovery.set(None),
            Err(error) if logout_can_retry(error) => {
                let scope = self.client_scope_untracked();
                if Some(scope.generation) == finished_generation
                    && scope.generation < u64::MAX
                    && self.observed_logout_target().as_ref() == Ok(&target)
                {
                    self.logout_recovery.set(Some(LogoutRecovery {
                        target,
                        retry_scope: Some(scope),
                    }));
                }
            }
            Err(_) => {}
        }
        result
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    fn finish_initial_loading(&self) {
        // Startup may lose a race to an explicit sign-in/out. Its rejected restore
        // must not clear the loading flag belonging to that other transition.
        if self
            .scope
            .try_get_untracked()
            .is_some_and(|scope| !scope.is_pending())
        {
            self.loading_state.update(|loading| *loading = false);
        }
    }

    pub fn is_token_expired(&self) -> bool {
        self.session
            .try_get()
            .flatten()
            .map(|s| s.is_expired(now_unix_secs()))
            .unwrap_or(true)
    }

    pub fn secs_until_expiry(&self) -> i64 {
        self.session
            .try_get()
            .flatten()
            .map(|s| s.secs_until_expiry(now_unix_secs()))
            .unwrap_or(0)
    }

    #[cfg(target_arch = "wasm32")]
    fn secs_until_expiry_untracked(&self) -> i64 {
        self.session
            .try_get_untracked()
            .flatten()
            .map(|s| s.secs_until_expiry(now_unix_secs()))
            .unwrap_or(0)
    }

    pub async fn refresh_session(&self) -> Result<(), AuthError> {
        let auth = self.clone();
        self.with_provider_lock(true, async move { auth.refresh_session_locked().await })
            .await
    }

    fn expected_session_id(&self) -> Result<Option<String>, AuthError> {
        self.session
            .try_get_untracked()
            .ok_or(AuthError::Network)?
            .map(|session| {
                crate::core::session_id_from_access_token(&session.token)
                    .filter(|id| crate::core::canonical_session_id(id))
                    .ok_or(AuthError::Http(409))
            })
            .transpose()
    }

    fn settle_failed_refresh(&self, transition: ScopeTransition, error: AuthError) -> AuthError {
        let expected_generation = transition.started_scope.generation.checked_add(1);
        if !transition.complete(false) {
            return AuthError::Network;
        }
        // Do not infer this from an access-token read, timeout, malformed
        // reply, or ownership conflict. The refresh operation itself refused.
        if error == AuthError::Unauthorized
            && let Some(generation) = expected_generation
            && generation < u64::MAX
            && self
                .scope
                .try_get_untracked()
                .is_some_and(|scope| scope.generation == generation)
        {
            let _ = self
                .reauthentication_generation
                .try_update(|slot| *slot = Some(generation));
        }
        error
    }

    async fn refresh_session_locked(&self) -> Result<(), AuthError> {
        self.refresh_session_for_tenant_locked(None).await
    }

    async fn refresh_session_for_tenant_locked(
        &self,
        startup_tenant: Option<String>,
    ) -> Result<(), AuthError> {
        if self.logout_is_unconfirmed() {
            return Err(AuthError::Http(409));
        }
        let expected = self.expected_session_id()?;
        #[cfg(target_arch = "wasm32")]
        if expected.is_none() && startup_tenant.is_none() {
            // A guest or invalidated provider must not turn an ordinary
            // refresh action into discovery of whichever cookie is present.
            return Err(AuthError::Http(409));
        }
        let previous_session = self.session.try_get_untracked().ok_or(AuthError::Network)?;
        let previous_user = self.user.try_get_untracked().ok_or(AuthError::Network)?;
        if previous_session.is_some() != previous_user.is_some() {
            return Err(AuthError::Http(409));
        }
        let tenant = previous_session
            .as_ref()
            .map(|session| session.tenant.clone())
            .or_else(storage::get_tenant);
        if startup_tenant.as_ref().is_some_and(|pinned| {
            expected.is_some()
                || tenant.as_ref() != Some(pinned)
                || !storage::matches_request_tenant(pinned)
        }) {
            return Err(AuthError::Http(409));
        }
        if let Some(tenant) = tenant.as_deref() {
            self.check_credential_tenant(tenant)?;
            if !storage::matches_request_tenant(tenant) {
                return Err(AuthError::Http(409));
            }
        }
        let mut transition = self.begin_transition(false, false, expected.is_none())?;
        let Some(tenant) = tenant else {
            // With no workspace to send, silent restoration cannot proceed.
            return Err(self.settle_failed_refresh(transition, AuthError::Unauthorized));
        };
        // Even an admin provider without a fixed host tenant must fence
        // this particular refresh to the tenant captured before dispatch.
        transition.request_tenant = Some(tenant.clone());
        if !transition.is_current() {
            return Err(AuthError::Http(409));
        }
        let result = transport::refresh_session_unlocked(tenant.clone(), expected).await;
        if !transition.is_current() {
            return Err(AuthError::Network);
        }
        let (new_session, new_user) = match result {
            Ok(Some(value)) => value,
            Ok(None) => {
                // An absent native-host cookie establishes guest only when no in-memory
                // identity was already present. A 401 or malformed cookie is not absence.
                let guest = previous_session.is_none();
                return if transition.complete(guest) {
                    Err(AuthError::Unauthorized)
                } else {
                    Err(AuthError::Network)
                };
            }
            Err(error) => return Err(self.settle_failed_refresh(transition, error)),
        };
        if new_session.tenant != tenant
            || !refresh_matches_identity(
                previous_session.as_ref(),
                previous_user.as_ref(),
                &new_session,
                &new_user,
            )
        {
            self.session_state.set(None);
            self.user_state.set(None);
            // Do not rebind a mismatched cookie on a second refresh attempt.
            // Drop abandons this document's lease; reload or a new provider is required.
            drop(transition);
            return Err(AuthError::Http(409));
        }
        self.session_state.set(Some(new_session));
        self.user_state.set(Some(new_user));
        if transition.complete(true) {
            Ok(())
        } else {
            Err(AuthError::Network)
        }
    }

    /// Revalidate an already observed session when still usable, otherwise
    /// renew its exact lineage. Browser discovery without an observed session
    /// is owned exclusively by the mounted provider's cold-start path.
    pub async fn restore_session(&self) -> Result<(), AuthError> {
        let Some(session) = self.session.try_get_untracked() else {
            return Err(AuthError::Network);
        };
        if restore_needs_refresh(session.as_ref(), now_unix_secs()) {
            self.refresh_session().await
        } else {
            self.fetch_current_user().await
        }
    }

    pub async fn fetch_current_user(&self) -> Result<(), AuthError> {
        let auth = self.clone();
        self.with_provider_lock(true, async move { auth.fetch_current_user_locked().await })
            .await
    }

    async fn fetch_current_user_locked(&self) -> Result<(), AuthError> {
        if self.logout_is_unconfirmed() {
            return Err(AuthError::Http(409));
        }
        let transition = self.begin_scope_transition(false)?;
        if !transition.is_current() {
            return Err(AuthError::Network);
        }
        let Some(session) = self.session.try_get_untracked().flatten() else {
            transition.complete(false);
            return Err(AuthError::Unauthorized);
        };
        let result =
            transport::fetch_current_user(session.token.clone(), session.tenant.clone()).await;
        if !transition.is_current() {
            return Err(AuthError::Network);
        }
        match result {
            Ok(Some(mut user)) => {
                let previous = self.user.try_get_untracked().flatten();
                if previous
                    .as_ref()
                    .is_some_and(|previous| previous.id != user.id)
                {
                    self.user_state.set(None);
                    self.session_state.set(None);
                    drop(transition);
                    return Err(AuthError::Http(409));
                }
                // Current-user transports do not attest email verification.
                // A read-only observation cannot lift a credential restriction.
                user.email_verification_required |= previous
                    .as_ref()
                    .is_some_and(|previous| previous.email_verification_required);
                self.user_state.set(Some(user));
                if transition.complete(true) {
                    Ok(())
                } else {
                    Err(AuthError::Network)
                }
            }
            Ok(None) => {
                self.user_state.set(None);
                transition.complete(false);
                Err(AuthError::Unauthorized)
            }
            Err(error) => {
                transition.complete(false);
                Err(error)
            }
        }
    }

    pub(super) fn protected_route_status(&self) -> ProtectedRouteStatus {
        self.protected_route_status_at(now_unix_secs(), cfg!(target_arch = "wasm32"))
    }

    fn protected_route_status_at(&self, now: i64, browser: bool) -> ProtectedRouteStatus {
        use ProtectedRouteStatus::*;

        let scope = self.client_scope();
        if scope.generation < u64::MAX
            && (self.is_loading.try_get().unwrap_or_default() || scope.is_pending())
        {
            return Checking;
        }
        if let Some(recovery) = self.logout_recovery.try_get().flatten() {
            // Track projection changes in the rendered status too; dispatch
            // independently checks the target again under the browser lock.
            let matches_target = self.session.try_get().flatten().is_some_and(|session| {
                session.tenant == recovery.target.tenant
                    && crate::core::session_id_from_access_token(&session.token).as_ref()
                        == Some(&recovery.target.session_id)
            });
            return SignOutUnconfirmed(
                recovery
                    .retry_scope
                    .filter(|retry| *retry == scope && matches_target),
            );
        }
        if scope.generation == u64::MAX {
            // An abandoned transition can retain its pending bit. No active
            // operation will settle this provider; recovery needs a new page.
            return Unconfirmed;
        }
        if scope.is_ready() {
            return match (
                self.session.try_get().flatten(),
                self.user.try_get().flatten(),
            ) {
                (Some(session), Some(user)) if !session.is_expired(now) => {
                    if user.email_verification_required {
                        VerifyEmail
                    } else {
                        Admitted
                    }
                }
                (None, None) if browser => SignIn,
                // On SSR an empty snapshot can also mean skipped/exchange
                // failure. It is not evidence that the credential is absent.
                _ => Unconfirmed,
            };
        }
        #[cfg(target_arch = "wasm32")]
        if browser
            && self
                .foreign_logout
                .try_get()
                .flatten()
                .is_some_and(|(tenant, epoch)| {
                    epoch.is_some()
                        && browser_epoch::matches(&epoch)
                        && self.request_tenant_is_current()
                        && storage::matches_request_tenant(&tenant)
                })
        {
            // A confirmed peer logout may offer sign-in. The scope remains
            // unverified, so guest operations and stale cookie intents stay blocked.
            return SignIn;
        }
        if self.reauthentication_generation.try_get().flatten() == Some(scope.generation) {
            return SignIn;
        }
        Unconfirmed
    }

    pub fn is_authenticated(&self) -> bool {
        self.client_scope().is_ready()
            && self
                .user
                .try_get()
                .flatten()
                .is_some_and(|user| !user.email_verification_required)
            && self.session.try_get().flatten().is_some()
            && !self.is_token_expired()
    }

    /// Do not hand an unverified or otherwise uncertain session to transport consumers.
    pub fn get_token(&self) -> Option<String> {
        self.get_token_at(now_unix_secs())
    }

    fn get_token_at(&self, now: i64) -> Option<String> {
        if !self.client_scope().is_ready() {
            return None;
        }
        let user = self.user.try_get().flatten()?;
        let session = self.session.try_get().flatten()?;
        crate::model::access_session_is_usable(&session, &user, now).then_some(session.token)
    }

    pub fn get_tenant(&self) -> Option<String> {
        if !self.client_scope().is_ready() {
            return None;
        }
        self.session.try_get().flatten().map(|s| s.tenant)
    }
}

fn mailbox_observation_matches(
    user: &AuthUser,
    actor_id: &str,
    confirmed_email: Option<&str>,
) -> bool {
    !user.email_verification_required
        && user.id == actor_id
        && !user.email.trim().is_empty()
        && confirmed_email.is_none_or(|email| user.email == email)
}

/// A refresh may update role/permissions, but never silently replace the
/// tenant, subject or session lineage already projected by this provider.
fn refresh_matches_identity(
    previous_session: Option<&AuthSession>,
    previous_user: Option<&AuthUser>,
    next_session: &AuthSession,
    next_user: &AuthUser,
) -> bool {
    match (previous_session, previous_user) {
        (None, None) => {
            !next_user.id.trim().is_empty()
                && crate::core::session_id_from_access_token(&next_session.token)
                    .is_some_and(|id| crate::core::canonical_session_id(&id))
        }
        (Some(session), Some(user)) => {
            session.tenant == next_session.tenant
                && user.id == next_user.id
                && crate::core::session_id_from_access_token(&session.token)
                    .zip(crate::core::session_id_from_access_token(
                        &next_session.token,
                    ))
                    .is_some_and(|(old, new)| old == new)
        }
        _ => false,
    }
}

impl Default for AuthContext {
    fn default() -> Self {
        Self::new()
    }
}

/// Install the canonical lifecycle under the current Leptos Owner.
/// Hosts composing disjoint roots in one WASM must retain that owner
/// until every consumer has been disposed.
pub fn provide_auth_context(tenant_slug: Option<String>) -> AuthContext {
    if let Some(parent) = use_context::<AuthContext>()
        && parent.can_reuse_for_tenant(tenant_slug.as_deref())
    {
        // The existing owner already supplies the signals, listener and
        // refresh timer. A nested view must not start a second lifecycle.
        return parent;
    }
    let auth_context = AuthContext::for_request_tenant(tenant_slug);
    provide_context(auth_context.clone());

    #[cfg(target_arch = "wasm32")]
    let binding_ready = auth_context.scope.get_untracked().generation < u64::MAX;
    #[cfg(target_arch = "wasm32")]
    let listeners_ready = binding_ready && auth_context.install_epoch_listeners();
    #[cfg(target_arch = "wasm32")]
    if binding_ready && !listeners_ready {
        auth_context.scope.update(ClientAuthScope::abandon);
        auth_context.user_state.set(None);
        auth_context.session_state.set(None);
        auth_context.loading_state.set(false);
        auth_context
            .error_state
            .set(Some(AuthError::Network.to_string()));
    }

    #[cfg(target_arch = "wasm32")]
    if listeners_ready {
        // Credentials are never read from browser storage: restore the
        // session from the server-held HttpOnly cookie (silent
        // refresh), keeping the loading flag up so protected routes
        // do not flash the login form first.
        let auth_for_init = auth_context.clone();
        let initial_scope = auth_context.scope.get_untracked();
        Effect::new(move |previous: Option<()>| {
            if previous.is_none() {
                let auth = auth_for_init.clone();
                spawn_local(async move {
                    // An explicit credential action or foreign event may win
                    // before this deferred mount task is first polled.
                    if auth.scope.try_get_untracked() != Some(initial_scope)
                        || auth.is_loading.try_get_untracked() != Some(true)
                    {
                        return;
                    }
                    let empty = auth.session.try_get_untracked() == Some(None)
                        && auth.user.try_get_untracked() == Some(None);
                    let result = if empty {
                        if auth.startup_tenant.is_some() {
                            auth.restore_cold_start().await
                        } else if auth.epoch_is_current() && storage::get_tenant().is_none() {
                            // No tenant was available at mount. Offer explicit
                            // sign-in without starting ambient-cookie discovery.
                            let _ = auth.reauthentication_generation.try_update(|slot| {
                                *slot = Some(initial_scope.generation);
                            });
                            Err(AuthError::Unauthorized)
                        } else {
                            Err(AuthError::Http(409))
                        }
                    } else if auth.epoch_is_current() {
                        auth.restore_session().await
                    } else {
                        auth.invalidate_foreign_projection();
                        return;
                    };
                    if let Err(err) = result {
                        if auth.scope.try_get_untracked() == Some(initial_scope) {
                            let _ = auth
                                .error_state
                                .try_update(|slot| *slot = Some(err.to_string()));
                        }
                        tracing::debug!(
                            ?err,
                            "initial session restore failed or session not present"
                        );
                    }
                    auth.finish_initial_loading();
                });
            }
        });

        let auth_for_interval = auth_context.clone();
        use_interval_fn(
            move || {
                let auth = auth_for_interval.clone();
                spawn_local(async move {
                    if auth.logout_is_unconfirmed()
                        || !auth.epoch_is_current()
                        || auth
                            .scope
                            .try_get_untracked()
                            .is_none_or(|scope| scope.is_pending() || scope.generation == u64::MAX)
                        || auth.session.try_get_untracked().flatten().is_none()
                    {
                        return;
                    }
                    let secs = auth.secs_until_expiry_untracked();
                    // Access expiry does not revoke the independently-lived refresh
                    // session. A sleeping tab must attempt renewal, not log out.
                    if secs < 300
                        && let Err(err) = auth.refresh_session().await
                    {
                        tracing::warn!(?err, "proactive session refresh failed");
                    }
                });
            },
            60_000,
        );
    }

    auth_context
}

#[component]
pub fn AuthProvider(
    children: Children,
    #[prop(optional)] tenant_slug: Option<String>,
) -> impl IntoView {
    provide_auth_context(tenant_slug);
    children()
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn disjoint_consumers_reuse_the_explicit_auth_owner() {
        let root = Owner::new();
        let auth = root.with(|| provide_auth_context(Some("shop".into())));
        // Native SSR uses request-sandboxed signal arenas. Sibling
        // consumers must share the logical request's arena; distinct SSR
        // roots cannot share signals (unlike browser roots in one WASM).
        let first = root.child();
        let second = root.child();
        let a = first.with(|| {
            provide_context(auth.clone());
            provide_auth_context(Some("shop".into()))
        });
        let b = second.with(|| {
            provide_context(auth.clone());
            provide_auth_context(Some("shop".into()))
        });
        root.with(|| {
            auth.user_state.set(Some(user()));
            assert_eq!(a.user().get_untracked(), Some(user()));
            assert_eq!(b.user().get_untracked(), Some(user()));
            first.cleanup();
            assert_eq!(b.user().get_untracked(), Some(user()));
            second.cleanup();
            root.cleanup();
            assert_eq!(auth.user().try_get_untracked(), None);
        });
    }

    #[test]
    fn compatible_nested_provider_reuses_owner_without_weakening_tenant_binding() {
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::for_request_tenant(Some("shop".into()));
            assert!(auth.can_reuse_for_tenant(None));
            assert!(auth.can_reuse_for_tenant(Some("shop")));
            assert!(!auth.can_reuse_for_tenant(Some("other")));
            assert!(!AuthContext::new().can_reuse_for_tenant(Some("shop")));
        });
    }

    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    #[test]
    fn document_admission_waits_for_verified_scope_and_never_reuses_a_generation() {
        use super::super::document::tests::snapshot;
        let owner = Owner::new();
        owner.with(|| {
            storage::provide_server_auth_snapshot(snapshot());
            let auth = AuthContext::new();
            let marker = auth.document_binding("document-nonce").unwrap();
            let old = auth
                .admit_document_binding(&marker, "document-nonce")
                .unwrap();
            assert!(old.is_current());
            auth.scope.update(|scope| assert!(scope.begin()));
            assert!(auth.document_binding("document-nonce").is_none());
            assert!(
                auth.admit_document_binding(&marker, "document-nonce")
                    .is_none()
            );
            assert!(!old.is_current());
            auth.scope.update(|scope| scope.finish(true));
            assert_eq!(
                auth.document_binding("document-nonce"),
                Some(marker.clone())
            );
            assert!(!old.is_current());
            let fresh_marker = auth.document_binding("new-document-nonce").unwrap();
            let fresh = auth
                .admit_document_binding(&fresh_marker, "new-document-nonce")
                .unwrap();
            assert!(fresh.is_current());
            auth.invalidate_foreign_projection();
            assert!(!fresh.is_current());
            assert!(auth.document_binding("document-nonce").is_none());
        });
    }

    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    #[test]
    fn document_handoff_is_one_shot_after_the_initial_owner_settles() {
        use super::super::document::tests::snapshot;
        use super::super::document::{DocumentAuthHandoff, DocumentAuthHandoffStatus as Status};
        let owner = Owner::new();
        owner.with(|| {
            storage::provide_server_auth_snapshot(snapshot());
            let auth = AuthContext::new();
            let marker = auth.document_binding("document-nonce").unwrap();
            auth.scope.update(|scope| assert!(scope.begin()));
            let handoff =
                DocumentAuthHandoff::start(auth.clone(), marker.as_str(), "document-nonce");
            handoff.observe();
            assert_eq!(handoff.status(), Status::Pending);
            assert!(handoff.admission().is_none());
            auth.scope.update(|scope| scope.finish(true));
            handoff.observe();
            assert_eq!(handoff.status(), Status::Admitted);
            let admitted = handoff.admission().unwrap();

            let mismatch = DocumentAuthHandoff::start(auth.clone(), marker.as_str(), "wrong-nonce");
            mismatch.observe();
            assert_eq!(mismatch.status(), Status::Retired);
            let malformed = DocumentAuthHandoff::start(auth.clone(), "invalid", "document-nonce");
            malformed.observe();
            assert_eq!(malformed.status(), Status::Retired);

            let policy_refused =
                DocumentAuthHandoff::start(auth.clone(), marker.as_str(), "document-nonce");
            policy_refused.observe();
            let previously_matched = policy_refused.admission().unwrap();
            policy_refused.retire();
            assert!(!previously_matched.is_current());
            policy_refused.observe();
            assert_eq!(policy_refused.status(), Status::Retired);
            assert!(policy_refused.admission().is_none());

            auth.scope.update(|scope| assert!(scope.begin()));
            assert_eq!(handoff.status(), Status::Retired);
            assert!(!admitted.is_current());
            handoff.observe();
            auth.scope.update(|scope| scope.finish(true));
            assert_eq!(auth.document_binding("document-nonce"), Some(marker));
            handoff.observe();
            mismatch.observe();
            assert_eq!(handoff.status(), Status::Retired);
            assert!(handoff.admission().is_none());
            assert_eq!(mismatch.status(), Status::Retired);
        });
    }

    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    #[test]
    fn document_admission_retires_when_user_projection_changes_even_without_new_generation() {
        use super::super::document::tests::snapshot;
        let owner = Owner::new();
        owner.with(|| {
            storage::provide_server_auth_snapshot(snapshot());
            let auth = AuthContext::new();
            let marker = auth.document_binding("document-nonce").unwrap();
            let admission = auth
                .admit_document_binding(&marker, "document-nonce")
                .unwrap();
            let original = auth.user().get_untracked().unwrap();
            auth.user_state
                .update(|user| user.as_mut().unwrap().permissions.clear());
            assert!(!admission.is_current());
            auth.user_state.set(Some(original));
            assert_eq!(
                auth.document_binding("document-nonce"),
                Some(marker.clone())
            );
            assert!(!admission.is_current());
            let replacement_marker = auth.document_binding("new-document-nonce").unwrap();
            let replacement = auth
                .admit_document_binding(&replacement_marker, "new-document-nonce")
                .unwrap();
            replacement.retire();
            assert!(!replacement.is_current());
        });
    }

    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    #[test]
    fn document_admission_never_survives_provider_cleanup() {
        use super::super::document::tests::snapshot;
        let owner = Owner::new();
        owner.with(|| {
            storage::provide_server_auth_snapshot(snapshot());
            let auth = AuthContext::new();
            let marker = auth.document_binding("document-nonce").unwrap();
            let admission = auth
                .admit_document_binding(&marker, "document-nonce")
                .unwrap();
            assert!(admission.is_current());
            owner.cleanup();
            assert!(!admission.is_current());
        });
    }

    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    #[test]
    fn document_admission_cannot_be_restored_by_a_marker_or_unverified_identity() {
        use super::super::document::tests::snapshot;
        let origin = Owner::new();
        let marker = origin.with(|| {
            storage::provide_server_auth_snapshot(snapshot());
            AuthContext::new()
                .document_binding("document-nonce")
                .unwrap()
        });
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            assert!(
                auth.admit_document_binding(&marker, "document-nonce")
                    .is_none()
            );
            assert!(auth.get_token().is_none());
        });
        origin.cleanup();
    }

    #[test]
    fn duplicate_foreign_notifications_do_not_churn_the_invalidated_scope() {
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            auth.session_state.set(Some(session()));
            auth.user_state.set(Some(user()));
            let before = auth.scope.get_untracked();
            auth.invalidate_foreign_projection();
            let invalidated = auth.scope.get_untracked();
            assert_ne!(before, invalidated);
            assert!(!invalidated.is_ready());
            assert_eq!(auth.get_token(), None);
            assert_eq!(auth.user().get_untracked(), None);
            auth.invalidate_foreign_projection();
            assert_eq!(auth.scope.get_untracked(), invalidated);
        });
    }

    #[test]
    fn foreign_host_binding_never_exposes_snapshot_or_admits_a_transition() {
        let owner = Owner::new();
        owner.with(|| {
            storage::provide_server_auth_snapshot(storage::ServerAuthSnapshot {
                session: Some(session()),
                user: Some(user()),
            });
            let auth = AuthContext::for_request_tenant(Some("other-shop".into()));
            assert_eq!(auth.user().get_untracked(), None);
            assert_eq!(auth.session().get_untracked(), None);
            assert_eq!(auth.get_token(), None);
            assert!(!auth.client_scope().is_ready());
            assert_eq!(auth.client_scope().generation, u64::MAX);
            assert!(auth.begin_scope_transition(true).is_err());
            assert!(auth.begin_scope_transition(false).is_err());
            assert_eq!(storage::get_tenant().as_deref(), Some("shop"));
        });
    }

    #[test]
    fn bound_provider_rejects_foreign_credential_intents_before_io() {
        use futures_util::FutureExt;
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::for_request_tenant(Some("shop".into()));
            let scope = auth.client_scope_untracked();
            assert_eq!(
                auth.sign_in_locked("a@example.test".into(), "password".into(), "other".into())
                    .now_or_never(),
                Some(Err(AuthError::Unauthorized))
            );
            assert_eq!(
                auth.sign_up_locked(
                    "a@example.test".into(),
                    "password".into(),
                    None,
                    "other".into()
                )
                .now_or_never(),
                Some(Err(AuthError::Unauthorized))
            );
            assert_eq!(auth.client_scope_untracked(), scope);
        });
    }

    #[test]
    fn invalidated_transition_cannot_verify_a_different_scope() {
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            let transition = auth.begin_scope_transition(false).unwrap();
            auth.scope.update(|scope| scope.set_verified(false));
            assert!(!transition.complete(true));
            assert_eq!(auth.client_scope().generation, u64::MAX);
            assert!(!auth.client_scope().is_ready());
            assert!(auth.begin_scope_transition(false).is_err());
        });
    }

    #[test]
    fn disposed_provider_never_verifies_a_late_transition() {
        let owner = Owner::new();
        let (auth, transition) = owner.with(|| {
            let auth = AuthContext::new();
            let transition = auth.begin_scope_transition(false).unwrap();
            (auth, transition)
        });
        owner.cleanup();
        assert!(!transition.complete(true));
        assert!(!auth.client_scope().is_ready());
        assert!(!auth.client_scope_untracked().is_ready());
        assert_eq!(auth.get_token(), None);
        assert!(auth.is_token_expired());
        assert!(auth.begin_scope_transition(false).is_err());
    }

    fn session() -> AuthSession {
        AuthSession {
            token: "access".into(),
            expires_at: i64::MAX,
            tenant: "shop".into(),
        }
    }

    #[test]
    fn restoring_session_refreshes_before_using_expiring_access() {
        let session = AuthSession {
            expires_at: 1_000,
            ..session()
        };
        assert!(restore_needs_refresh(None, 939));
        assert!(!restore_needs_refresh(Some(&session), 939));
        assert!(restore_needs_refresh(Some(&session), 940));
        assert!(restore_needs_refresh(Some(&session), 1_000));
    }

    fn user() -> AuthUser {
        AuthUser {
            id: "user".into(),
            email: "user@example.test".into(),
            name: None,
            role: "user".into(),
            email_verification_required: false,
            permissions: Vec::new(),
        }
    }

    #[test]
    fn protected_route_keeps_an_unconfirmed_session_on_the_original_page() {
        use ProtectedRouteStatus::*;
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            assert_eq!(auth.protected_route_status_at(100, false), Unconfirmed);
            assert_eq!(auth.protected_route_status_at(100, true), SignIn);

            auth.user_state.set(Some(user()));
            auth.session_state.set(Some(session()));
            assert_eq!(auth.protected_route_status_at(100, true), Admitted);

            let transition = auth.begin_scope_transition(false).unwrap();
            assert_eq!(auth.protected_route_status_at(100, true), Checking);
            assert_eq!(
                auth.settle_failed_refresh(transition, AuthError::Network),
                AuthError::Network
            );
            assert_eq!(auth.protected_route_status_at(100, true), Unconfirmed);
            assert!(auth.session().get_untracked().is_some());
            assert_eq!(auth.get_token(), None);

            let transition = auth.begin_scope_transition(false).unwrap();
            assert!(transition.complete(true));
            assert_eq!(auth.protected_route_status_at(100, true), Admitted);
        });
    }

    #[test]
    fn protected_route_sign_in_evidence_is_scoped_to_the_renewal_that_was_denied() {
        use ProtectedRouteStatus::*;
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            let transition = auth.begin_scope_transition(false).unwrap();
            assert_eq!(
                auth.settle_failed_refresh(transition, AuthError::Unauthorized),
                AuthError::Unauthorized
            );
            assert_eq!(auth.protected_route_status_at(100, true), SignIn);

            let transition = auth.begin_scope_transition(false).unwrap();
            assert_eq!(auth.protected_route_status_at(100, true), Checking);
            assert_eq!(
                auth.settle_failed_refresh(transition, AuthError::Http(409)),
                AuthError::Http(409)
            );
            assert_eq!(auth.protected_route_status_at(100, true), Unconfirmed);
            let transition = auth.begin_scope_transition(false).unwrap();
            drop(transition);
            assert_eq!(auth.protected_route_status_at(100, true), Unconfirmed);
        });
    }

    #[test]
    fn protected_route_requires_fresh_verified_observation_before_email_redirect() {
        use ProtectedRouteStatus::*;
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            let mut identity = user();
            identity.email_verification_required = true;
            auth.user_state.set(Some(identity));
            auth.session_state.set(Some(AuthSession {
                expires_at: 1_000,
                ..session()
            }));
            assert_eq!(auth.protected_route_status_at(939, false), VerifyEmail);
            assert_eq!(auth.protected_route_status_at(940, true), Unconfirmed);
            auth.scope.update(|scope| scope.set_verified(false));
            assert_eq!(auth.protected_route_status_at(939, true), Unconfirmed);
        });
    }

    #[test]
    fn mailbox_reconciliation_requires_the_current_actor_and_confirmed_address() {
        let mut observed = user();
        assert!(mailbox_observation_matches(
            &observed,
            &observed.id,
            Some(&observed.email)
        ));
        assert!(!mailbox_observation_matches(
            &observed,
            "another-user",
            Some(&observed.email)
        ));
        assert!(!mailbox_observation_matches(
            &observed,
            &observed.id,
            Some("different@example.test")
        ));
        assert!(mailbox_observation_matches(&observed, &observed.id, None));
        assert!(!mailbox_observation_matches(
            &observed,
            "another-user",
            None
        ));
        let mut empty = observed.clone();
        empty.email.clear();
        assert!(!mailbox_observation_matches(&empty, &empty.id, None));
        observed.email_verification_required = true;
        assert!(!mailbox_observation_matches(&observed, &observed.id, None));
        assert!(!mailbox_observation_matches(
            &observed,
            &observed.id,
            Some(&observed.email)
        ));
    }

    #[test]
    fn account_name_receipt_changes_only_name_and_requires_current_actor_and_scope() {
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            let original = AuthUser {
                permissions: vec!["pages:update".to_owned()],
                ..user()
            };
            auth.session_state.set(Some(session()));
            auth.user_state.set(Some(original.clone()));
            let scope = auth.client_scope_untracked();

            assert!(!auth.accept_account_name(scope, "other-user", Some("Wrong".into())));
            assert_eq!(auth.user.get(), Some(original.clone()));
            assert!(auth.accept_account_name(scope, &original.id, Some("Saved".into())));
            assert_eq!(
                auth.user.get(),
                Some(AuthUser {
                    name: Some("Saved".into()),
                    ..original.clone()
                }),
            );
            assert_eq!(auth.session.get(), Some(session()));
            assert!(auth.accept_account_name(scope, &original.id, None));
            assert_eq!(auth.user.get(), Some(original.clone()));

            auth.scope.update(|scope| scope.set_verified(true));
            assert!(!auth.accept_account_name(scope, &original.id, Some("Late".into())));
            assert_eq!(auth.user.get(), Some(original));
        });
    }

    fn logout_session() -> AuthSession {
        AuthSession {
            token: "header.eyJzZXNzaW9uX2lkIjoiMTExMTExMTEtMTExMS00MTExLTgxMTEtMTExMTExMTExMTExIn0.signature".into(),
            ..session()
        }
    }

    #[test]
    fn failed_logout_retains_identity_for_retry_without_verifying_guest() {
        use ProtectedRouteStatus::*;
        use futures_util::FutureExt;

        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            auth.session_state.set(Some(logout_session()));
            auth.user_state.set(Some(user()));
            let target = auth.observed_logout_target().unwrap();
            let auth_for_memo = auth.clone();
            let token = Memo::new(move |_| auth_for_memo.get_token());
            assert!(token.get().is_some());
            let failed = auth
                .sign_out_with(target.clone(), |observed| {
                    assert_eq!(observed, target);
                    assert_eq!(observed.tenant, "shop");
                    std::future::ready(Err(AuthError::Network))
                })
                .now_or_never();
            assert_eq!(failed, Some(Err(AuthError::Network)));
            assert_eq!(auth.session.get_untracked(), Some(logout_session()));
            assert_eq!(auth.user.get_untracked(), Some(user()));
            assert!(auth.error.get_untracked().is_some());
            assert!(!auth.client_scope_untracked().is_ready());
            assert!(!auth.is_authenticated());
            assert_eq!(token.get(), None);
            assert_eq!(auth.get_tenant(), None);
            assert!(!auth.is_loading.get_untracked());
            let scope = auth.client_scope_untracked();
            assert_eq!(
                auth.protected_route_status_at(100, true),
                SignOutUnconfirmed(Some(scope))
            );
            assert_eq!(
                auth.refresh_session_locked().now_or_never(),
                Some(Err(AuthError::Http(409)))
            );
            assert_eq!(
                auth.fetch_current_user_locked().now_or_never(),
                Some(Err(AuthError::Http(409)))
            );

            let retried = auth
                .sign_out_with(auth.logout_retry_target(scope).unwrap(), |observed| {
                    assert_eq!(observed, target);
                    std::future::ready(Ok(()))
                })
                .now_or_never();
            assert_eq!(retried, Some(Ok(())));
            assert_eq!(auth.session.get_untracked(), None);
            assert_eq!(auth.user.get_untracked(), None);
            assert_eq!(auth.error.get_untracked(), None);
            assert_eq!(token.get(), None);
            assert_eq!(auth.get_tenant(), None);
            assert!(auth.client_scope_untracked().is_ready());
            assert_eq!(auth.protected_route_status_at(100, true), SignIn);
            assert!(auth.logout_retry_target(scope).is_err());
        });
    }

    #[test]
    fn logout_retry_cannot_use_another_lineage_or_a_definitive_conflict() {
        use ProtectedRouteStatus::*;
        use futures_util::FutureExt;

        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            auth.session_state.set(Some(logout_session()));
            auth.user_state.set(Some(user()));
            let target = auth.observed_logout_target().unwrap();
            assert_eq!(
                auth.sign_out_with(target.clone(), |_| std::future::ready(Err(AuthError::Network)))
                    .now_or_never(),
                Some(Err(AuthError::Network))
            );
            let scope = auth.client_scope_untracked();
            assert_eq!(auth.sign_out(scope).now_or_never(), Some(Err(AuthError::Http(409))));
            auth.session_state.set(Some(AuthSession {
                token: "header.eyJzZXNzaW9uX2lkIjoiMjIyMjIyMjItMjIyMi00MjIyLTgyMjItMjIyMjIyMjIyMjIyIn0.signature".into(),
                ..logout_session()
            }));
            assert_eq!(auth.logout_retry_target(scope), Err(AuthError::Http(409)));
            assert_eq!(auth.protected_route_status_at(100, true), SignOutUnconfirmed(None));

            auth.session_state.set(Some(logout_session()));
            assert_eq!(
                auth.sign_out_with(target, |_| std::future::ready(Err(AuthError::Http(409))))
                    .now_or_never(),
                Some(Err(AuthError::Http(409)))
            );
            assert_eq!(auth.protected_route_status_at(100, true), SignOutUnconfirmed(None));
            assert!(auth.logout_retry_target(auth.client_scope_untracked()).is_err());
        });
    }

    #[test]
    fn reactive_credentials_follow_scope_and_session_transitions() {
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            auth.session_state.set(Some(session()));
            auth.user_state.set(Some(user()));
            let auth_for_memo = auth.clone();
            let credentials =
                Memo::new(move |_| (auth_for_memo.get_token(), auth_for_memo.get_tenant()));
            assert_eq!(
                credentials.get(),
                (Some("access".into()), Some("shop".into()))
            );
            assert_eq!(auth.session(), auth.clone().session());

            let transition = auth.begin_scope_transition(true).unwrap();
            assert_eq!(credentials.get(), (None, None));
            assert_eq!(auth.user().get_untracked(), None);
            assert_eq!(auth.session().get_untracked(), None);
            auth.session_state.set(Some(AuthSession {
                token: "other-access".into(),
                tenant: "other-shop".into(),
                ..session()
            }));
            auth.user_state.set(Some(user()));
            assert_eq!(credentials.get(), (None, None));
            assert!(transition.complete(true));
            assert_eq!(
                credentials.get(),
                (Some("other-access".into()), Some("other-shop".into()))
            );
        });
    }

    #[test]
    fn failed_identity_switch_retires_old_pair_and_logout_retry() {
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            auth.session_state.set(Some(logout_session()));
            auth.user_state.set(Some(user()));
            let original_scope = auth.client_scope_untracked();
            let target = auth.observed_logout_target().unwrap();
            auth.logout_recovery.set(Some(LogoutRecovery {
                target,
                retry_scope: Some(original_scope),
            }));
            let transition = auth.begin_scope_transition(true).unwrap();
            assert_eq!(auth.session().get_untracked(), None);
            assert_eq!(auth.user().get_untracked(), None);
            assert!(!auth.logout_is_unconfirmed());
            assert!(transition.complete(false));
            assert!(!auth.client_scope_untracked().is_ready());
            assert_ne!(auth.client_scope_untracked(), original_scope);
            assert_eq!(auth.expected_session_id(), Ok(None));
            assert!(auth.logout_retry_target(original_scope).is_err());
            assert_eq!(auth.get_token(), None);
        });
    }

    #[test]
    fn refresh_cannot_substitute_tenant_subject_or_session_lineage() {
        let mut old = session();
        old.token = "header.eyJzZXNzaW9uX2lkIjoib25lIn0.signature".into();
        let mut next = old.clone();
        next.token = "header.eyJzZXNzaW9uX2lkIjoib25lIn0.newsignature".into();
        let previous_user = user();
        let mut next_user = previous_user.clone();
        next_user.permissions.push("pages:read".into());
        assert!(refresh_matches_identity(
            Some(&old),
            Some(&previous_user),
            &next,
            &next_user
        ));
        next_user.id = "other".into();
        assert!(!refresh_matches_identity(
            Some(&old),
            Some(&previous_user),
            &next,
            &next_user
        ));
        next_user.id = previous_user.id.clone();
        next.tenant = "other".into();
        assert!(!refresh_matches_identity(
            Some(&old),
            Some(&previous_user),
            &next,
            &next_user
        ));
        next.tenant = old.tenant.clone();
        next.token = "header.eyJzZXNzaW9uX2lkIjoidHdvIn0.signature".into();
        assert!(!refresh_matches_identity(
            Some(&old),
            Some(&previous_user),
            &next,
            &next_user
        ));
        assert!(!refresh_matches_identity(
            Some(&old),
            None,
            &next,
            &next_user
        ));
        assert!(!refresh_matches_identity(None, None, &next, &next_user));
        let discovered = logout_session();
        assert!(refresh_matches_identity(
            None,
            None,
            &discovered,
            &next_user
        ));
        next_user.id.clear();
        assert!(!refresh_matches_identity(
            None,
            None,
            &discovered,
            &next_user
        ));
    }

    #[test]
    fn pending_or_unverified_projection_is_not_authenticated() {
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            auth.session_state.set(Some(session()));
            auth.user_state.set(Some(user()));
            assert!(auth.is_authenticated());
            let transition = auth.begin_scope_transition(false).unwrap();
            assert!(!auth.is_authenticated());
            assert!(transition.complete(false));
            assert!(!auth.is_authenticated());
            assert_eq!(auth.get_token(), None);
        });
    }

    #[test]
    fn email_verification_requirement_blocks_authentication_and_access_tokens() {
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            auth.session_state.set(Some(session()));
            let mut pending_user = user();
            pending_user.email_verification_required = true;
            auth.user_state.set(Some(pending_user));

            assert!(!auth.is_authenticated());
            assert_eq!(auth.get_token(), None);
            // The tenant remains available to the public verification flow.
            assert_eq!(auth.get_tenant().as_deref(), Some("shop"));
        });
    }

    #[test]
    fn credentials_stop_at_the_refresh_safety_boundary_without_losing_lineage() {
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            let retained = AuthSession {
                expires_at: 1_000,
                ..logout_session()
            };
            auth.session_state.set(Some(retained.clone()));
            auth.user_state.set(Some(user()));

            assert_eq!(auth.get_token_at(939), Some(retained.token.clone()));
            assert_eq!(auth.get_token_at(940), None);
            assert_eq!(auth.get_token_at(1_000), None);
            assert_eq!(auth.get_token(), None);
            assert_eq!(auth.session().get_untracked(), Some(retained));
            assert!(auth.expected_session_id().unwrap().is_some());
            assert!(auth.observed_logout_target().is_ok());
        });
    }

    #[test]
    fn startup_does_not_clear_another_pending_transitions_loading() {
        let owner = Owner::new();
        owner.with(|| {
            let auth = AuthContext::new();
            let transition = auth.begin_scope_transition(true).unwrap();
            auth.loading_state.set(true);
            auth.finish_initial_loading();
            assert!(auth.is_loading.get_untracked());
            assert!(transition.complete(true));
            auth.finish_initial_loading();
            assert!(!auth.is_loading.get_untracked());
        });
    }

    #[test]
    fn a_logout_response_after_disposal_never_clears_or_publishes() {
        use std::{
            cell::Cell,
            future::{Future, poll_fn},
            rc::Rc,
            task::{Context, Poll, Waker},
        };

        let owner = Owner::new();
        let auth = owner.with(|| {
            let auth = AuthContext::new();
            auth.session_state.set(Some(logout_session()));
            auth.user_state.set(Some(user()));
            auth
        });
        let ready = Rc::new(Cell::new(false));
        let completed = ready.clone();
        let mut logout = Box::pin(auth.sign_out_with(
            auth.observed_logout_target().unwrap(),
            move |_| {
                poll_fn(move |_| {
                    if completed.get() {
                        Poll::Ready(Ok(()))
                    } else {
                        Poll::Pending
                    }
                })
            },
        ));
        let mut context = Context::from_waker(Waker::noop());
        assert!(logout.as_mut().poll(&mut context).is_pending());
        owner.cleanup();
        ready.set(true);
        assert_eq!(
            logout.as_mut().poll(&mut context),
            Poll::Ready(Err(AuthError::Network))
        );
        assert!(!auth.client_scope_untracked().is_ready());
        assert_eq!(auth.get_token(), None);
    }
}
