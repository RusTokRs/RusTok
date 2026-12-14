use crate::model::{AuthError, AuthSession, AuthUser};

#[cfg(target_arch = "wasm32")]
use crate::core::{ADMIN_SESSION_KEY, ADMIN_TENANT_KEY, ADMIN_TOKEN_KEY, ADMIN_USER_KEY};

/// Request-scoped authentication state supplied by an SSR host.
///
/// The host remains responsible for validating its cookie/session and constructing this snapshot.
/// `rustok-auth-ui` only exposes it to existing `AuthContext` consumers, so UI modules do not branch
/// on browser vs server storage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerAuthSnapshot {
    pub session: Option<AuthSession>,
    pub user: Option<AuthUser>,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn provide_server_auth_snapshot(snapshot: ServerAuthSnapshot) {
    leptos::prelude::provide_context(snapshot);
}

#[cfg(target_arch = "wasm32")]
pub fn provide_server_auth_snapshot(_snapshot: ServerAuthSnapshot) {}

// ─── Browser storage ────────────────────────────────────────────────────────
//
// Credential material is never persisted in the browser. The access
// token and user profile live only in these in-memory cells (page
// lifetime); the refresh token lives in an HttpOnly cookie owned by
// the server (directly, for CSR, or via the SSR host's BFF cookie).
// The only LocalStorage entry kept is the tenant slug — not a
// credential — so a reload knows which tenant to silently refresh
// against. Keys written by the previous LocalStorage-based build are
// deleted on sight.

#[cfg(target_arch = "wasm32")]
mod memory {
    use crate::model::{AuthSession, AuthUser};
    use crate::transport::browser_epoch;
    use std::cell::RefCell;

    // One verified pair and its exact origin epoch, never separate projections.
    thread_local! {
        static IDENTITY: RefCell<Option<(browser_epoch::Epoch, AuthSession, AuthUser)>> = const { RefCell::new(None) };
    }

    pub fn publish(epoch: browser_epoch::Epoch, session: AuthSession, user: AuthUser) {
        IDENTITY.with(|cell| *cell.borrow_mut() = Some((epoch, session, user)));
    }

    pub(super) fn replace_user(
        session: &AuthSession,
        previous: &AuthUser,
        updated: &AuthUser,
        epoch: &browser_epoch::Epoch,
    ) -> bool {
        IDENTITY.with(|cell| {
            let mut cell = cell.borrow_mut();
            let Some((observed_epoch, observed_session, observed_user)) = cell.as_mut() else {
                return false;
            };
            if observed_epoch != epoch
                || observed_session != session
                || observed_user != previous
                || !browser_epoch::matches(epoch)
                || super::read_tenant().as_deref() != Some(session.tenant.as_str())
            {
                return false;
            }
            *observed_user = updated.clone();
            true
        })
    }

    pub(super) fn current() -> Option<(AuthSession, AuthUser)> {
        IDENTITY.with(|cell| {
            let mut cell = cell.borrow_mut();
            if cell.as_ref().is_some_and(|(epoch, session, _)| {
                !browser_epoch::matches(epoch)
                    || super::read_tenant().as_deref() != Some(session.tenant.as_str())
            }) {
                *cell = None;
            }
            cell.as_ref()
                .map(|(_, session, user)| (session.clone(), user.clone()))
        })
    }

    pub fn load_session() -> Option<AuthSession> {
        current().map(|(session, _)| session)
    }
    pub fn load_user() -> Option<AuthUser> {
        current().map(|(_, user)| user)
    }
    pub fn clear() {
        IDENTITY.with(|cell| *cell.borrow_mut() = None);
    }
}

/// Remove credential entries persisted by older builds that kept the
/// session in LocalStorage.
#[cfg(target_arch = "wasm32")]
fn purge_legacy_persisted_credentials() {
    if let Ok(storage) = browser_storage() {
        for key in [ADMIN_SESSION_KEY, ADMIN_TOKEN_KEY, ADMIN_USER_KEY] {
            if let Err(error) = storage.remove_item(key) {
                tracing::debug!(?error, key, "failed to purge legacy credential key");
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn browser_storage() -> Result<web_sys::Storage, AuthError> {
    web_sys::window()
        .ok_or(AuthError::Network)?
        .local_storage()
        .map_err(|_| AuthError::Network)?
        .ok_or(AuthError::Network)
}

#[cfg(target_arch = "wasm32")]
fn read_tenant() -> Option<String> {
    read_tenant_checked().ok().flatten()
}

#[cfg(target_arch = "wasm32")]
fn read_tenant_checked() -> Result<Option<String>, AuthError> {
    browser_storage()?
        .get_item(ADMIN_TENANT_KEY)
        .map_err(|_| AuthError::Network)?
        .map(|encoded| serde_json::from_str(&encoded).map_err(|_| AuthError::Unauthorized))
        .transpose()
}

#[cfg(target_arch = "wasm32")]
fn write_tenant(tenant: &str) -> Result<(), AuthError> {
    let encoded = serde_json::to_string(tenant).map_err(|_| AuthError::Network)?;
    browser_storage()?
        .set_item(ADMIN_TENANT_KEY, &encoded)
        .map_err(|_| AuthError::Network)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn load_identity() -> (Option<AuthSession>, Option<AuthUser>) {
    purge_legacy_persisted_credentials();
    memory::current().map_or((None, None), |(session, user)| (Some(session), Some(user)))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn load_identity() -> (Option<AuthSession>, Option<AuthUser>) {
    leptos::prelude::use_context::<ServerAuthSnapshot>()
        .map_or((None, None), |snapshot| (snapshot.session, snapshot.user))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn publish_identity(
    session: &AuthSession,
    user: &AuthUser,
    epoch: &crate::transport::browser_epoch::Epoch,
) -> Result<(), AuthError> {
    purge_legacy_persisted_credentials();
    if !crate::transport::browser_epoch::matches(epoch) {
        return Err(AuthError::Http(409));
    }
    write_tenant(&session.tenant)?;
    if !crate::transport::browser_epoch::matches(epoch) {
        return Err(AuthError::Http(409));
    }
    memory::publish(epoch.clone(), session.clone(), user.clone());
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn publish_identity(
    _session: &AuthSession,
    _user: &AuthUser,
    _epoch: &crate::transport::browser_epoch::Epoch,
) -> Result<(), AuthError> {
    Ok(())
}

/// Update the existing verified pair without writing a tenant key or publishing a new epoch.
#[cfg(target_arch = "wasm32")]
pub(crate) fn replace_projected_user(
    session: &AuthSession,
    previous: &AuthUser,
    updated: &AuthUser,
    epoch: &crate::transport::browser_epoch::Epoch,
) -> bool {
    memory::replace_user(session, previous, updated, epoch)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn replace_projected_user(
    _session: &AuthSession,
    _previous: &AuthUser,
    _updated: &AuthUser,
    _epoch: &crate::transport::browser_epoch::Epoch,
) -> bool {
    // The host's SSR snapshot is immutable input, not a second mutable projection.
    true
}

#[cfg(target_arch = "wasm32")]
pub fn load_session() -> Result<AuthSession, AuthError> {
    purge_legacy_persisted_credentials();
    memory::load_session().ok_or(AuthError::Unauthorized)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_session() -> Result<AuthSession, AuthError> {
    leptos::prelude::use_context::<ServerAuthSnapshot>()
        .and_then(|snapshot| snapshot.session)
        .ok_or(AuthError::Unauthorized)
}

#[cfg(target_arch = "wasm32")]
pub fn load_user() -> Result<AuthUser, AuthError> {
    memory::load_user().ok_or(AuthError::Unauthorized)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_user() -> Result<AuthUser, AuthError> {
    leptos::prelude::use_context::<ServerAuthSnapshot>()
        .and_then(|snapshot| snapshot.user)
        .ok_or(AuthError::Unauthorized)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn clear_session() {
    purge_legacy_persisted_credentials();
    memory::clear();
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn clear_session() {}

/// Select a usable bearer from the same verified identity pair. The raw
/// session projection remains available for refresh and explicit logout.
pub(crate) fn request_session() -> Option<AuthSession> {
    let (session, user) = load_identity();
    let session = session?;
    let user = user?;
    crate::model::access_session_is_usable(&session, &user, crate::transport::now_unix_secs())
        .then_some(session)
}

pub fn get_token() -> Option<String> {
    request_session().map(|session| session.token)
}

/// Check both the persisted public tenant and any in-memory session. This detects a tenant
/// change in another tab even when this tab still holds an older access token.
pub fn matches_request_tenant(tenant: &str) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        let stored = read_tenant();
        stored.as_deref() == Some(tenant)
            && memory::load_session().is_none_or(|session| session.tenant == tenant)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        get_tenant().is_none_or(|current| current == tenant)
    }
}

/// Bind a host-resolved public tenant to the existing canonical browser tenant key.
/// This is request metadata, not authentication: never replace an existing foreign tenant or
/// manufacture a session. Guest requests and silent refresh must use the page's resolved tenant.
pub fn bind_request_tenant(tenant: &str) -> Result<(), AuthError> {
    if tenant.trim().is_empty()
        || tenant != tenant.trim()
        || tenant.len() > 255
        || tenant.chars().any(char::is_control)
    {
        return Err(AuthError::Unauthorized);
    }
    #[cfg(target_arch = "wasm32")]
    {
        // Malformed or unreadable metadata is not proof that the key is absent.
        match read_tenant_checked()? {
            Some(current) if current == tenant => {}
            Some(_) => return Err(AuthError::Unauthorized),
            None => write_tenant(tenant)?,
        }
        if !matches_request_tenant(tenant) {
            return Err(AuthError::Unauthorized);
        }
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        // SSR uses the validated request; no browser/session override.
        if !matches_request_tenant(tenant) {
            return Err(AuthError::Unauthorized);
        }
        Ok(())
    }
}

#[cfg(target_arch = "wasm32")]
pub fn get_tenant() -> Option<String> {
    memory::load_session()
        .map(|session| session.tenant)
        .or_else(read_tenant)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn get_tenant() -> Option<String> {
    leptos::prelude::use_context::<ServerAuthSnapshot>()
        .and_then(|snapshot| snapshot.session)
        .map(|session| session.tenant)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bearer_reader_requires_a_usable_complete_snapshot() {
        let owner = leptos::prelude::Owner::new();
        owner.with(|| {
            let session = AuthSession {
                token: "token".into(),
                expires_at: i64::MAX,
                tenant: "shop".into(),
            };
            let mut user = AuthUser {
                id: "user".into(),
                email: "user@example.test".into(),
                name: None,
                role: "customer".into(),
                permissions: Vec::new(),
                email_verification_required: false,
            };
            provide_server_auth_snapshot(ServerAuthSnapshot {
                session: Some(session.clone()),
                user: None,
            });
            assert_eq!(get_token(), None);
            provide_server_auth_snapshot(ServerAuthSnapshot {
                session: Some(session.clone()),
                user: Some(user.clone()),
            });
            assert_eq!(get_token().as_deref(), Some("token"));
            user.email_verification_required = true;
            provide_server_auth_snapshot(ServerAuthSnapshot {
                session: Some(session.clone()),
                user: Some(user.clone()),
            });
            assert_eq!(get_token(), None);
            user.email_verification_required = false;
            provide_server_auth_snapshot(ServerAuthSnapshot {
                session: Some(AuthSession {
                    expires_at: 0,
                    ..session
                }),
                user: Some(user),
            });
            assert_eq!(get_token(), None);
            assert!(load_session().is_ok());
        });
    }

    #[test]
    fn server_snapshot_is_plain_request_scoped_data() {
        let snapshot = ServerAuthSnapshot {
            session: Some(AuthSession {
                token: "token".to_string(),
                expires_at: 42,
                tenant: "demo".to_string(),
            }),
            user: Some(AuthUser {
                id: "user".to_string(),
                email: "user@example.test".to_string(),
                name: None,
                role: "admin".to_string(),
                permissions: Vec::new(),
                email_verification_required: false,
            }),
        };
        assert_eq!(snapshot.session.as_ref().unwrap().tenant, "demo");
        assert_eq!(snapshot.user.as_ref().unwrap().role, "admin");
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn host_tenant_binding_never_replaces_a_foreign_canonical_session() {
        let owner = leptos::prelude::Owner::new();
        owner.with(|| {
            provide_server_auth_snapshot(ServerAuthSnapshot {
                session: Some(AuthSession {
                    token: "secret".into(),
                    expires_at: 42,
                    tenant: "shop".into(),
                }),
                user: None,
            });
            assert!(bind_request_tenant("shop").is_ok());
            assert!(bind_request_tenant("other-shop").is_err());
            assert_eq!(get_tenant().as_deref(), Some("shop"));
            assert!(bind_request_tenant(" ").is_err());
            assert!(bind_request_tenant("sh\nop").is_err());
        });
    }
}
