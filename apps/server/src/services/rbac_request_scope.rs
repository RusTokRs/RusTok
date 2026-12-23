use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, Utc};
use rustok_api::{AuthPrincipalKind, Permission};
use rustok_auth::{
    AuthAdminMutationContext, AuthAdminMutationError, CredentialAuthority,
    OAuthAdminCredentialEvidence,
};
use rustok_core::UserRole;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RbacRequestScope {
    pub tenant_id: Uuid,
    pub actor_id: Uuid,
    pub permissions: Vec<Permission>,
    pub role: UserRole,
    credential: Option<RequestCredentialAuthority>,
    admitted_epoch: Option<u64>,
    static_revision: Option<Arc<rustok_rbac::StaticActorAuthorityRevision>>,
    module_policy_authority:
        Option<Arc<super::rbac_module_availability::RequestModulePolicyAuthority>>,
    // Losing verification already observed at admission must not keep an
    // authenticated snapshot alive, even when the runtime policy is absent here.
    email_verified_at_admission: bool,
}

/// Facts admitted by the common JWT extractor, never transport input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RequestCredentialAuthority {
    pub(crate) principal_kind: AuthPrincipalKind,
    pub(crate) session_id: Uuid,
    pub(crate) expires_at: DateTime<Utc>,
    pub(crate) recovery_revision: i64,
    pub(crate) oauth: Option<OAuthCredentialEvidence>,
}

/// Compatibility name for the single owner DTO; construction stays in the
/// host JWT extractor, not in module transports.
pub(crate) type OAuthCredentialEvidence = OAuthAdminCredentialEvidence;

pub(crate) fn oauth_credential_from_registration(
    row: &crate::models::oauth_tokens::Model,
    client_id: Uuid,
    scopes: &[String],
) -> OAuthCredentialEvidence {
    OAuthCredentialEvidence {
        registration_id: row.id,
        app_id: row.app_id,
        client_id,
        token_hash: row.token_hash.clone(),
        issued_at: row.created_at.with_timezone(&Utc),
        consent_granted_at: row.consent_granted_at,
        scopes: scopes.to_vec(),
    }
}

impl RequestCredentialAuthority {
    pub(crate) fn typed(&self) -> Option<CredentialAuthority> {
        match self.principal_kind {
            AuthPrincipalKind::DirectUser if !self.session_id.is_nil() && self.oauth.is_none() => {
                Some(CredentialAuthority::DirectSession {
                    session_id: self.session_id,
                    expires_at: self.expires_at,
                    recovery_revision: self.recovery_revision,
                })
            }
            AuthPrincipalKind::DelegatedUser => Some(CredentialAuthority::DelegatedOAuth {
                registration: self.oauth.clone()?,
                expires_at: self.expires_at,
                recovery_revision: self.recovery_revision,
            }),
            AuthPrincipalKind::Service => Some(CredentialAuthority::ServiceOAuth {
                registration: self.oauth.clone()?,
                expires_at: self.expires_at,
            }),
            _ => None,
        }
    }
}

impl RbacRequestScope {
    pub fn new(
        tenant_id: Uuid,
        actor_id: Uuid,
        mut permissions: Vec<Permission>,
        role: UserRole,
    ) -> Self {
        permissions.sort_by_cached_key(|permission| permission.to_string());
        permissions.dedup();
        Self {
            tenant_id,
            actor_id,
            permissions,
            role,
            credential: None,
            admitted_epoch: None,
            static_revision: None,
            module_policy_authority: None,
            email_verified_at_admission: false,
        }
    }

    /// Authenticated HTTP/WS scopes carry the original credential ceiling.
    /// The grant-only constructor remains for trusted internal scopes and fixtures.
    pub(crate) fn authenticated(
        current: &crate::extractors::auth::CurrentUser,
        deadline: DateTime<Utc>,
    ) -> Self {
        let mut scope = Self::new(
            current.user.tenant_id,
            current.user.id,
            current.permissions.clone(),
            current.inferred_role.clone(),
        );
        scope.admitted_epoch = Some(current.rbac_epoch);
        scope.static_revision = current.static_authority_revision.clone();
        scope.module_policy_authority = current.module_policy_authority.clone();
        scope.email_verified_at_admission = current.user.is_email_verified();
        scope.credential = Some(RequestCredentialAuthority {
            principal_kind: current.principal_kind,
            session_id: current.session_id,
            expires_at: deadline.min(current.access_token_expires_at),
            recovery_revision: current.user.recovery_revision,
            oauth: current.oauth_credential.clone(),
        });
        scope
    }

    pub(crate) fn epoch_is_current(&self) -> bool {
        self.admitted_epoch.is_none_or(|epoch| {
            super::rbac_runtime::request_authority_epoch(self.tenant_id, self.actor_id)
                == Some(epoch)
        })
    }

    #[cfg(test)]
    pub(crate) fn admin_credential(&self) -> Option<CredentialAuthority> {
        if !self.epoch_is_current() {
            return None;
        }
        self.credential.as_ref()?.typed()
    }

    fn matches(&self, tenant_id: &Uuid, actor_id: &Uuid) -> bool {
        self.tenant_id == *tenant_id && self.actor_id == *actor_id
    }
}

struct RbacRequestScopeState {
    scope: RbacRequestScope,
    valid: AtomicBool,
}

impl RbacRequestScopeState {
    fn new(scope: RbacRequestScope) -> Self {
        Self {
            scope,
            valid: AtomicBool::new(true),
        }
    }

    fn is_valid(&self) -> bool {
        if !self.valid.load(Ordering::Acquire) {
            return false;
        }
        if let Some(credential) = &self.scope.credential {
            // Expiry and clock failure are terminal for this snapshot,
            // including all captured clones.
            if !rustok_auth::application_clock::local_now()
                .is_ok_and(|now| now < credential.expires_at)
            {
                self.valid.store(false, Ordering::Release);
                return false;
            }
        }
        // Check after sampling time, so invalidation during that check is
        // observed before returning the original authority.
        if !self.scope.epoch_is_current() {
            self.valid.store(false, Ordering::Release);
            return false;
        }
        self.valid.load(Ordering::Acquire)
    }

    fn matches_valid(&self, tenant_id: &Uuid, actor_id: &Uuid) -> bool {
        self.scope.matches(tenant_id, actor_id) && self.is_valid()
    }
}

tokio::task_local! {
    static CURRENT_RBAC_SCOPE: Option<Arc<RbacRequestScopeState>>;
}

pub async fn with_rbac_request_scope<F>(scope: Option<RbacRequestScope>, future: F) -> F::Output
where
    F: Future,
{
    // An explicit unauthenticated nested boundary must mask any outer
    // authenticated request. Never inherit its credential by accident.
    let owner = scope.map(OwnedRbacRequestScope::new);
    with_owned_rbac_scope(owner.as_ref(), future).await
}

/// The non-cloneable lifetime owner of an admitted request or connection.
/// Captures may share the state, but cannot extend its owner's lifetime.
/// HTTP owns this guard for handler execution; WebSocket owns it across polls.
pub(crate) struct OwnedRbacRequestScope(Arc<RbacRequestScopeState>);

impl OwnedRbacRequestScope {
    pub(crate) fn new(scope: RbacRequestScope) -> Self {
        Self(Arc::new(RbacRequestScopeState::new(scope)))
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.0.is_valid()
    }

    pub(crate) fn matches_valid(&self, observed: &RbacRequestScope) -> bool {
        &self.0.scope == observed && self.is_valid()
    }

    pub(crate) fn invalidate(&self) {
        self.0.valid.store(false, Ordering::Release);
    }
}

impl Drop for OwnedRbacRequestScope {
    fn drop(&mut self) {
        // Completion, cancellation and unwind revoke every captured clone.
        // Never allow a detached callback to outlive the admitted owner.
        self.invalidate();
    }
}

pub(crate) async fn with_owned_rbac_scope<F: Future>(
    scope: Option<&OwnedRbacRequestScope>,
    future: F,
) -> F::Output {
    CURRENT_RBAC_SCOPE
        .scope(scope.map(|scope| Arc::clone(&scope.0)), future)
        .await
}

/// Host-only capture of the original direct request authority for isolated
/// callbacks and asynchronous native document reads. Clones share the lifetime
/// and invalidation flag; no credentials cross the worker transport.
/// The durable session/role and module policy must still be rechecked.
#[derive(Clone)]
pub(crate) struct CapturedDirectRequestScope(Arc<RbacRequestScopeState>);

impl CapturedDirectRequestScope {
    pub(crate) fn capture(tenant_id: Uuid, actor_id: Uuid) -> Option<Self> {
        CURRENT_RBAC_SCOPE
            .try_with(|state| {
                let state = state.as_ref()?;
                let credential = state.scope.credential.as_ref()?;
                (state.matches_valid(&tenant_id, &actor_id)
                    && credential.principal_kind == AuthPrincipalKind::DirectUser
                    && credential.typed().is_some())
                .then(|| Self(Arc::clone(state)))
            })
            .ok()
            .flatten()
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.0.is_valid()
    }

    pub(crate) fn expires_at(&self) -> DateTime<Utc> {
        // Construction requires the original authenticated credential.
        self.0
            .scope
            .credential
            .as_ref()
            .expect("captured credential")
            .expires_at
    }

    pub(crate) async fn run<F: Future>(&self, future: F) -> F::Output {
        CURRENT_RBAC_SCOPE
            .scope(Some(Arc::clone(&self.0)), future)
            .await
    }
}

/// A missing scope permits the caller's explicit unscoped path; an invalid
/// matching scope is an error, never an equivalent absence.
fn checked_scope_value<T>(
    tenant_id: &Uuid,
    actor_id: &Uuid,
    read: impl FnOnce(&RbacRequestScope) -> T,
) -> crate::error::Result<Option<T>> {
    CURRENT_RBAC_SCOPE
        .try_with(|state| {
            let Some(state) = state
                .as_ref()
                .filter(|state| state.scope.matches(tenant_id, actor_id))
            else {
                return Ok(None);
            };
            if !state.is_valid() {
                return Err(invalidated_scope_error());
            }
            let value = read(&state.scope);
            if !state.is_valid() {
                return Err(invalidated_scope_error());
            }
            Ok(Some(value))
        })
        .unwrap_or(Ok(None))
}

/// Read the current direct request's identity, never a consumer parameter.
pub(crate) fn current_direct_user_identity() -> Option<(Uuid, Uuid)> {
    CURRENT_RBAC_SCOPE
        .try_with(|state| {
            let state = state.as_ref()?;
            let credential = state.scope.credential.as_ref()?;
            (state.is_valid()
                && credential.principal_kind == AuthPrincipalKind::DirectUser
                && credential.typed().is_some())
            .then_some((state.scope.tenant_id, state.scope.actor_id))
        })
        .ok()
        .flatten()
}

fn invalidated_scope_error() -> crate::error::Error {
    crate::error::Error::Cache("request RBAC snapshot was invalidated".to_string())
}

pub(crate) fn checked_permissions_for(
    tenant_id: &Uuid,
    actor_id: &Uuid,
) -> crate::error::Result<Option<Vec<Permission>>> {
    checked_scope_value(tenant_id, actor_id, |scope| scope.permissions.clone())
}

pub fn permissions_for(tenant_id: &Uuid, actor_id: &Uuid) -> Option<Vec<Permission>> {
    checked_permissions_for(tenant_id, actor_id).ok().flatten()
}

/// Distinguish an explicitly grant-only internal scope from a missing,
/// mismatched or invalidated scope. Never fall back to internal authority
/// when an authenticated request has lost its snapshot.
pub(crate) fn credential_for(
    tenant_id: &Uuid,
    actor_id: &Uuid,
) -> Option<Option<RequestCredentialAuthority>> {
    CURRENT_RBAC_SCOPE
        .try_with(|state| {
            let state = state.as_ref()?;
            state
                .matches_valid(tenant_id, actor_id)
                .then(|| state.scope.credential.clone())
        })
        .ok()
        .flatten()
}

/// Explicit command evidence must match the currently valid admitted scope.
/// The grant-only constructor is not a production administrative capability.
pub(crate) fn credential_for_admin(
    context: &AuthAdminMutationContext,
) -> Result<Option<RequestCredentialAuthority>, AuthAdminMutationError> {
    let scoped = credential_for(&context.tenant_id, &context.actor_id)
        .ok_or(AuthAdminMutationError::Unauthorized)?;
    match scoped {
        Some(evidence)
            if evidence.typed().as_ref() == Some(&context.credential_authority)
                && context.principal_kind == Some(evidence.principal_kind) =>
        {
            Ok(Some(evidence))
        }
        #[cfg(test)]
        None if context.credential_authority == CredentialAuthority::TrustedInternal => Ok(None),
        _ => Err(AuthAdminMutationError::Unauthorized),
    }
}

/// The caller has already matched the command credential and holds the
/// actor user mutation fence. Do not lose the verification requirement
/// observed at admission just because this path bypasses async scope reads.
pub(crate) fn ensure_admin_email_verification(
    context: &AuthAdminMutationContext,
    current_verified: bool,
) -> Result<(), AuthAdminMutationError> {
    let was_verified = checked_scope_value(&context.tenant_id, &context.actor_id, |scope| {
        scope.email_verified_at_admission
    })
    .map_err(|_| AuthAdminMutationError::Unauthorized)?
    .ok_or(AuthAdminMutationError::Unauthorized)?;
    if was_verified && !current_verified {
        invalidate_current_rbac_request_scope(&context.tenant_id, &context.actor_id);
        return Err(AuthAdminMutationError::Unauthorized);
    }
    Ok(())
}

pub(crate) fn bind_admin_context(
    tenant_id: Uuid,
    actor_id: Uuid,
    principal_kind: AuthPrincipalKind,
    locale: Option<String>,
) -> Result<AuthAdminMutationContext, AuthAdminMutationError> {
    let evidence = credential_for(&tenant_id, &actor_id)
        .flatten()
        .filter(|e| e.principal_kind == principal_kind)
        .ok_or(AuthAdminMutationError::Unauthorized)?;
    Ok(AuthAdminMutationContext {
        tenant_id,
        actor_id,
        request_id: None,
        locale,
        principal_kind: Some(principal_kind),
        credential_authority: evidence
            .typed()
            .ok_or(AuthAdminMutationError::Unauthorized)?,
    })
}

pub(crate) fn checked_role_for(
    tenant_id: &Uuid,
    actor_id: &Uuid,
) -> crate::error::Result<Option<UserRole>> {
    checked_scope_value(tenant_id, actor_id, |scope| scope.role.clone())
}

pub fn role_for(tenant_id: &Uuid, actor_id: &Uuid) -> Option<UserRole> {
    checked_role_for(tenant_id, actor_id).ok().flatten()
}

/// The HTTP/WS GraphQL admission marker is mandatory authority evidence.
/// Never interpret a lost or substituted task-local scope as a trusted call.
pub(crate) fn ensure_graphql_scope_binding(
    expected: &RbacRequestScope,
    auth: Option<&rustok_api::AuthContext>,
    principal: Option<AuthPrincipalKind>,
) -> crate::error::Result<()> {
    let auth = auth.ok_or_else(invalidated_scope_error)?;
    if !expected.matches(&auth.tenant_id, &auth.user_id)
        || !auth.permissions.iter().all(|permission| {
            rustok_rbac::has_effective_permission_in_set(&expected.permissions, permission)
        })
    {
        return Err(invalidated_scope_error());
    }
    if let Some(credential) = &expected.credential {
        let facts = AuthPrincipalKind::from_authenticated_facts(
            &auth.grant_type,
            auth.client_id,
            auth.session_id,
        );
        let oauth_matches = match &credential.oauth {
            Some(oauth) => auth.client_id == Some(oauth.client_id) && auth.scopes == oauth.scopes,
            None => auth.client_id.is_none() && auth.scopes.is_empty(),
        };
        if facts != Some(credential.principal_kind)
            || principal != facts
            || auth.session_id != credential.session_id
            || credential.typed().is_none()
            || !oauth_matches
        {
            return Err(invalidated_scope_error());
        }
    }

    let bound = CURRENT_RBAC_SCOPE
        .try_with(|state| {
            state
                .as_ref()
                .is_some_and(|state| &state.scope == expected && state.is_valid())
        })
        .unwrap_or(false);
    if !bound {
        return Err(invalidated_scope_error());
    }
    Ok(())
}

/// HTTP GraphQL may only bind the credential-bearing scope published by
/// the middleware, not a grant-only trusted internal scope. Check the
/// exact original permission snapshot before GraphQL expands implications.
pub(crate) fn ensure_http_graphql_scope_binding(
    expected: &RbacRequestScope,
    auth: &rustok_api::AuthContext,
    principal: AuthPrincipalKind,
) -> crate::error::Result<()> {
    let mut permissions = auth.permissions.clone();
    permissions.sort_by_cached_key(|permission| permission.to_string());
    permissions.dedup();
    if expected.credential.is_none() || permissions != expected.permissions {
        return Err(invalidated_scope_error());
    }
    ensure_graphql_scope_binding(expected, Some(auth), Some(principal))
}

/// Reject unscoped fallback for an invalidated or expired matching request snapshot.
///
/// Absence of a scope, or a scope for a different tenant/actor, retains the
/// existing persisted-grant behavior. Authenticated snapshots also observe
/// the process-local epoch; this is not a fence for already admitted checks
/// or invalidations not yet delivered by another replica.
pub(crate) fn ensure_scope_not_invalidated(
    tenant_id: &Uuid,
    actor_id: &Uuid,
) -> crate::error::Result<()> {
    let invalidated = CURRENT_RBAC_SCOPE
        .try_with(|state| {
            state
                .as_ref()
                .is_some_and(|state| state.scope.matches(tenant_id, actor_id) && !state.is_valid())
        })
        .unwrap_or(false);
    if invalidated {
        return Err(invalidated_scope_error());
    }
    Ok(())
}

/// Revalidate the original credential and static authority at an asynchronous
/// authorization boundary. Never refresh or widen the snapshot. These owner
/// reads are observations, not a transaction-spanning fence.
pub(crate) async fn ensure_scope_authority(
    db: Option<&sea_orm::DatabaseConnection>,
    tenant_id: &Uuid,
    actor_id: &Uuid,
) -> crate::error::Result<()> {
    ensure_scope_not_invalidated(tenant_id, actor_id)?;
    let state = CURRENT_RBAC_SCOPE
        .try_with(|state| {
            state
                .as_ref()
                .filter(|state| state.scope.matches(tenant_id, actor_id))
                .map(Arc::clone)
        })
        .ok()
        .flatten();
    let Some(state) = state else {
        return Ok(());
    };

    // Grant-only internal scopes are intentionally exempt. An authenticated
    // scope without its credential evidence is not a trusted internal call.
    if let Some(credential) = state.scope.credential.as_ref() {
        let result = match db {
            Some(db) => {
                crate::extractors::auth::revalidate_request_credential(
                    db,
                    *tenant_id,
                    *actor_id,
                    credential,
                    &state.scope.permissions,
                    state.scope.email_verified_at_admission,
                )
                .await
            }
            None => Err((
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "Database unavailable",
            )),
        };
        if let Err((status, _)) = result {
            // Never log the registration digest or private credential facts.
            tracing::debug!(%status, "Request credential revalidation denied");
            state.valid.store(false, Ordering::Release);
            return Err(invalidated_scope_error());
        }
        ensure_scope_not_invalidated(tenant_id, actor_id)?;
    } else if state.scope.admitted_epoch.is_some() {
        state.valid.store(false, Ordering::Release);
        return Err(invalidated_scope_error());
    }

    // Service OAuth has no persisted user membership, but it must pass the
    // credential check above. Authenticated humans need both observations.
    if let Some(expected) = state.scope.static_revision.as_ref() {
        let current = match db {
            Some(db) => rustok_rbac::static_actor_authority_covers_on(
                db,
                tenant_id,
                actor_id,
                &state.scope.permissions,
                expected.as_ref(),
            )
            .await
            .is_ok_and(|covers| covers),
            None => false,
        };
        if !current {
            state.valid.store(false, Ordering::Release);
        }
    } else if state
        .scope
        .credential
        .as_ref()
        .is_some_and(|credential| credential.principal_kind.is_human_user())
    {
        state.valid.store(false, Ordering::Release);
    }
    // Recheck the original module-policy evidence with the owner, not the
    // TTL cache. Failure or drift is terminal for all captured clones.
    ensure_scope_not_invalidated(tenant_id, actor_id)?;
    if let Some(policy) = &state.scope.module_policy_authority {
        let current = match db {
            Some(db) => policy
                .is_current(db, *tenant_id, &state.scope.permissions)
                .await
                .is_ok_and(|current| current),
            None => false,
        };
        if !current {
            state.valid.store(false, Ordering::Release);
        }
    }
    // Recheck the local epoch and credential deadline after the DB await.
    ensure_scope_not_invalidated(tenant_id, actor_id)
}

pub(crate) struct HostAdminDelegation(sea_orm::DatabaseConnection);

impl HostAdminDelegation {
    pub(crate) fn new(db: sea_orm::DatabaseConnection) -> Self {
        Self(db)
    }
}

#[async_trait::async_trait]
impl rustok_api::admin_delegation::AdminDelegationAuthority for HostAdminDelegation {
    async fn authorize(
        &self,
        auth: &rustok_api::AuthContext,
        module: &str,
        permission: Permission,
    ) -> Result<std::time::Duration, rustok_api::PortError> {
        use rustok_core::{PermissionScope, SecurityContext};

        let denied = || {
            rustok_api::PortError::forbidden(
                "admin_delegation.denied",
                "Current tenant-wide permission is required",
            )
        };
        let principal = AuthPrincipalKind::from_authenticated_facts(
            &auth.grant_type,
            auth.client_id,
            auth.session_id,
        )
        .filter(|kind| kind.is_human_user())
        .ok_or_else(denied)?;
        let scope = CURRENT_RBAC_SCOPE
            .try_with(|state| {
                state
                    .as_ref()
                    .filter(|state| state.scope.credential.is_some())
                    .map(Arc::clone)
            })
            .ok()
            .flatten()
            .ok_or_else(denied)?;
        ensure_graphql_scope_binding(&scope.scope, Some(auth), Some(principal))
            .map_err(|_| denied())?;
        // Use the narrower of the transport ceiling and the authenticated scope.
        // Keep the original inference of tenant-wide vs own-row access.
        let transport = rustok_core::security_context_from_access_token(
            auth.user_id,
            &auth.grant_type,
            &auth.permissions,
        );
        let admitted = SecurityContext::from_permissions(
            scope.scope.role.clone(),
            Some(auth.user_id),
            scope.scope.permissions.iter().copied(),
        );
        if transport.get_scope(permission.resource, permission.action) != PermissionScope::All
            || admitted.get_scope(permission.resource, permission.action) != PermissionScope::All
        {
            return Err(denied());
        }
        // The admitted scope carries the owner's exact effective decision.
        // A tenant override alone can disagree with inherited enablement,
        // dependency availability or a maintenance transition.
        let policy = scope
            .scope
            .module_policy_authority
            .as_ref()
            .ok_or_else(|| {
                rustok_api::PortError::unavailable(
                    "admin_delegation.policy_unavailable",
                    "Module policy unavailable",
                )
            })?;
        if !policy.availability().is_module_enabled(module) {
            return Err(rustok_api::PortError::forbidden(
                "admin_delegation.module_disabled",
                "Module is disabled for this tenant",
            ));
        }
        ensure_scope_authority(Some(&self.0), &auth.tenant_id, &auth.user_id)
            .await
            .map_err(|_| denied())?;
        ensure_graphql_scope_binding(&scope.scope, Some(auth), Some(principal))
            .map_err(|_| denied())?;
        let expires_at = scope
            .scope
            .credential
            .as_ref()
            .ok_or_else(denied)?
            .expires_at;
        let now = rustok_auth::application_clock::local_now().map_err(|_| denied())?;
        let remaining = (expires_at - now).to_std().map_err(|_| denied())?;
        Ok(remaining.min(std::time::Duration::from_secs(3)))
    }
}

/// Invalidate the current task-local RBAC snapshot when the mutation targets its exact actor.
///
/// Later scope-aware checks in this task fail rather than reuse the snapshot or fall back to
/// unscoped grants. This helper affects only the current task; cache invalidation also
/// advances the shared epoch checked by authenticated scopes in other tasks.
pub(crate) fn invalidate_current_rbac_request_scope(tenant_id: &Uuid, actor_id: &Uuid) {
    if let Err(error) = CURRENT_RBAC_SCOPE.try_with(|state| {
        if let Some(state) = state
            .as_ref()
            .filter(|state| state.scope.matches(tenant_id, actor_id))
        {
            state.valid.store(false, Ordering::Release);
        }
    }) {
        tracing::trace!(%error, "Current task has no active task-local RBAC scope to invalidate");
    }
}

/// Invalidate the snapshot in this task for a full-cache invalidation.
pub(crate) fn invalidate_current_rbac_request_scope_for_all() {
    if let Err(error) = CURRENT_RBAC_SCOPE.try_with(|state| {
        if let Some(state) = state {
            state.valid.store(false, Ordering::Release);
        }
    }) {
        tracing::trace!(%error, "Current task has no active task-local RBAC scope to invalidate");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn delegated_admin_denies_unbound_and_substituted_request_authority() {
        use rustok_api::PortErrorKind;
        use rustok_api::admin_delegation::AdminDelegationAuthority;

        let tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        let auth = rustok_api::AuthContext {
            user_id: user,
            tenant_id: tenant,
            session_id: Uuid::new_v4(),
            permissions: vec![Permission::POSTS_UPDATE],
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".into(),
        };
        let authority =
            HostAdminDelegation::new(sea_orm::Database::connect("sqlite::memory:").await.unwrap());
        let scope =
            RbacRequestScope::new(tenant, user, auth.permissions.clone(), UserRole::Customer);
        let denied = |error: rustok_api::PortError| {
            assert_eq!(error.kind, PortErrorKind::Forbidden);
            assert_eq!(error.code, "admin_delegation.denied");
        };
        denied(
            authority
                .authorize(&auth, "blog", Permission::POSTS_UPDATE)
                .await
                .unwrap_err(),
        );
        with_rbac_request_scope(Some(scope.clone()), async {
            denied(
                authority
                    .authorize(&auth, "blog", Permission::POSTS_UPDATE)
                    .await
                    .unwrap_err(),
            );
        })
        .await;

        let mut scope = scope;
        scope.credential = Some(RequestCredentialAuthority {
            principal_kind: AuthPrincipalKind::DirectUser,
            session_id: auth.session_id,
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            recovery_revision: 1,
            oauth: None,
        });
        with_rbac_request_scope(Some(scope), async {
            let mut changed = auth.clone();
            changed.permissions.push(Permission::POSTS_MANAGE);
            denied(
                authority
                    .authorize(&changed, "blog", Permission::POSTS_UPDATE)
                    .await
                    .unwrap_err(),
            );
            denied(
                authority
                    .authorize(&auth, "blog", Permission::POSTS_UPDATE)
                    .await
                    .unwrap_err(),
            );
        })
        .await;
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn admitted_scope_rejects_cross_task_and_pre_entry_epoch_changes() {
        use super::super::rbac_runtime::{
            invalidate_all_user_permissions_cache, invalidate_user_permissions_cache,
            request_authority_epoch,
        };

        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let fresh_scope = || {
            let mut scope = RbacRequestScope::new(
                tenant,
                actor,
                vec![Permission::USERS_MANAGE],
                UserRole::Admin,
            );
            scope.admitted_epoch = Some(request_authority_epoch(tenant, actor).unwrap());
            scope.credential = Some(RequestCredentialAuthority {
                principal_kind: AuthPrincipalKind::DirectUser,
                session_id: Uuid::new_v4(),
                expires_at: Utc::now() + chrono::Duration::minutes(5),
                recovery_revision: 1,
                oauth: None,
            });
            scope
        };

        let stale = fresh_scope();
        invalidate_user_permissions_cache(&tenant, &actor).await;
        with_rbac_request_scope(Some(stale), async {
            assert!(permissions_for(&tenant, &actor).is_none());
            assert!(ensure_scope_not_invalidated(&tenant, &actor).is_err());
        })
        .await;

        for full in [false, true] {
            with_rbac_request_scope(Some(fresh_scope()), async {
                assert!(permissions_for(&tenant, &actor).is_some());
                let captured = CapturedDirectRequestScope::capture(tenant, actor).unwrap();
                tokio::spawn(async move {
                    if full {
                        invalidate_all_user_permissions_cache().await;
                    } else {
                        invalidate_user_permissions_cache(&tenant, &actor).await;
                    }
                })
                .await
                .unwrap();
                assert!(permissions_for(&tenant, &actor).is_none());
                assert!(role_for(&tenant, &actor).is_none());
                assert!(credential_for(&tenant, &actor).is_none());
                assert!(ensure_scope_not_invalidated(&tenant, &actor).is_err());
                assert!(!captured.is_valid());
                captured
                    .run(async {
                        assert!(ensure_scope_not_invalidated(&tenant, &actor).is_err());
                    })
                    .await;
            })
            .await;
        }
        with_rbac_request_scope(Some(fresh_scope()), async {
            assert!(permissions_for(&tenant, &actor).is_some());
        })
        .await;
    }

    #[tokio::test]
    async fn request_scope_is_bound_to_exact_tenant_and_actor() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let scope = RbacRequestScope::new(
            tenant_id,
            actor_id,
            vec![Permission::USERS_READ],
            UserRole::Admin,
        );

        with_rbac_request_scope(Some(scope), async move {
            assert_eq!(
                permissions_for(&tenant_id, &actor_id),
                Some(vec![Permission::USERS_READ])
            );
            assert_eq!(role_for(&tenant_id, &actor_id), Some(UserRole::Admin));
            assert!(permissions_for(&tenant_id, &Uuid::new_v4()).is_none());
            assert!(permissions_for(&Uuid::new_v4(), &actor_id).is_none());
        })
        .await;
    }

    #[tokio::test]
    async fn checked_scope_read_distinguishes_absence_from_invalidation() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let scope =
            RbacRequestScope::new(tenant, actor, vec![Permission::USERS_READ], UserRole::Admin);
        assert!(checked_permissions_for(&tenant, &actor).unwrap().is_none());
        with_rbac_request_scope(Some(scope), async {
            assert_eq!(
                checked_permissions_for(&tenant, &actor).unwrap(),
                Some(vec![Permission::USERS_READ])
            );
            assert_eq!(
                checked_role_for(&tenant, &actor).unwrap(),
                Some(UserRole::Admin)
            );
            // Model invalidation while the snapshot value is being obtained.
            let result = checked_scope_value(&tenant, &actor, |scope| {
                invalidate_current_rbac_request_scope(&tenant, &actor);
                scope.permissions.clone()
            });
            assert!(matches!(result, Err(crate::error::Error::Cache(_))));
            assert!(checked_permissions_for(&tenant, &actor).is_err());
            assert!(checked_role_for(&tenant, &actor).is_err());
            assert!(
                checked_permissions_for(&tenant, &Uuid::new_v4())
                    .unwrap()
                    .is_none()
            );
        })
        .await;
        assert!(checked_role_for(&tenant, &actor).unwrap().is_none());
    }

    #[tokio::test]
    async fn request_scope_does_not_leak_after_future_completes() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        with_rbac_request_scope(
            Some(RbacRequestScope::new(
                tenant_id,
                actor_id,
                vec![Permission::USERS_LIST],
                UserRole::Manager,
            )),
            async {
                assert!(permissions_for(&tenant_id, &actor_id).is_some());
            },
        )
        .await;

        assert!(permissions_for(&tenant_id, &actor_id).is_none());
        assert!(ensure_scope_not_invalidated(&tenant_id, &actor_id).is_ok());
    }

    #[tokio::test]
    async fn exact_actor_invalidation_expires_the_request_snapshot() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let scope = RbacRequestScope::new(
            tenant_id,
            actor_id,
            vec![Permission::USERS_MANAGE],
            UserRole::Admin,
        );

        with_rbac_request_scope(Some(scope), async move {
            assert!(permissions_for(&tenant_id, &actor_id).is_some());
            invalidate_current_rbac_request_scope(&tenant_id, &actor_id);
            assert!(permissions_for(&tenant_id, &actor_id).is_none());
            assert!(role_for(&tenant_id, &actor_id).is_none());
            assert!(matches!(
                ensure_scope_not_invalidated(&tenant_id, &actor_id),
                Err(crate::error::Error::Cache(_))
            ));
            assert!(ensure_scope_not_invalidated(&tenant_id, &Uuid::new_v4()).is_ok());
            assert!(ensure_scope_not_invalidated(&Uuid::new_v4(), &actor_id).is_ok());
        })
        .await;
    }

    #[tokio::test]
    async fn unrelated_actor_invalidation_preserves_the_request_snapshot() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let scope = RbacRequestScope::new(
            tenant_id,
            actor_id,
            vec![Permission::USERS_READ],
            UserRole::Manager,
        );

        with_rbac_request_scope(Some(scope), async move {
            invalidate_current_rbac_request_scope(&tenant_id, &Uuid::new_v4());
            invalidate_current_rbac_request_scope(&Uuid::new_v4(), &actor_id);
            assert!(ensure_scope_not_invalidated(&tenant_id, &actor_id).is_ok());
            assert_eq!(
                permissions_for(&tenant_id, &actor_id),
                Some(vec![Permission::USERS_READ])
            );
        })
        .await;
    }

    #[tokio::test]
    async fn full_invalidation_expires_only_the_current_task_snapshot() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let scope = RbacRequestScope::new(
            tenant_id,
            actor_id,
            vec![Permission::USERS_READ],
            UserRole::Admin,
        );
        with_rbac_request_scope(Some(scope), async {
            invalidate_current_rbac_request_scope_for_all();
            assert!(permissions_for(&tenant_id, &actor_id).is_none());
            assert!(matches!(
                ensure_scope_not_invalidated(&tenant_id, &actor_id),
                Err(crate::error::Error::Cache(_))
            ));
        })
        .await;
        assert!(ensure_scope_not_invalidated(&tenant_id, &actor_id).is_ok());
    }

    #[tokio::test]
    async fn http_graphql_admission_reuses_original_validity_and_rejects_substitution() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let session = Uuid::new_v4();
        let principal = AuthPrincipalKind::DirectUser;
        let mut scope = RbacRequestScope::new(
            tenant,
            actor,
            vec![Permission::USERS_MANAGE],
            UserRole::Admin,
        );
        let grant_only = scope.clone();
        scope.credential = Some(RequestCredentialAuthority {
            principal_kind: principal,
            session_id: session,
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            recovery_revision: 1,
            oauth: None,
        });
        let auth = rustok_api::AuthContext {
            user_id: actor,
            tenant_id: tenant,
            session_id: session,
            permissions: scope.permissions.clone(),
            client_id: None,
            scopes: vec![],
            grant_type: "direct".into(),
        };
        assert!(ensure_http_graphql_scope_binding(&scope, &auth, principal).is_err());
        with_rbac_request_scope(Some(grant_only.clone()), async {
            assert!(ensure_http_graphql_scope_binding(&grant_only, &auth, principal).is_err());
        })
        .await;
        with_rbac_request_scope(Some(scope.clone()), async {
            assert!(ensure_http_graphql_scope_binding(&scope, &auth, principal).is_ok());
            let mut changed = auth.clone();
            changed.session_id = Uuid::new_v4();
            assert!(ensure_http_graphql_scope_binding(&scope, &changed, principal).is_err());
            changed = auth.clone();
            changed.permissions = vec![Permission::USERS_READ];
            assert!(ensure_http_graphql_scope_binding(&scope, &changed, principal).is_err());
            assert!(
                ensure_http_graphql_scope_binding(&scope, &auth, AuthPrincipalKind::Service)
                    .is_err()
            );
            invalidate_current_rbac_request_scope(&tenant, &actor);
            // Equal evidence must not revive the original invalidated state.
            assert!(ensure_http_graphql_scope_binding(&scope, &auth, principal).is_err());
            assert!(ensure_scope_not_invalidated(&tenant, &actor).is_err());
        })
        .await;
    }

    #[tokio::test]
    async fn credential_evidence_is_bound_to_exact_valid_scope() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let mut scope = RbacRequestScope::new(
            tenant,
            actor,
            vec![Permission::USERS_MANAGE],
            UserRole::Admin,
        );
        let credential = RequestCredentialAuthority {
            principal_kind: AuthPrincipalKind::DirectUser,
            session_id: Uuid::new_v4(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            recovery_revision: 7,
            oauth: None,
        };
        scope.credential = Some(credential.clone());
        with_rbac_request_scope(Some(scope), async {
            assert_eq!(credential_for(&tenant, &actor), Some(Some(credential)));
            assert_eq!(credential_for(&tenant, &Uuid::new_v4()), None);
            assert_eq!(credential_for(&Uuid::new_v4(), &actor), None);
            invalidate_current_rbac_request_scope(&tenant, &actor);
            assert_eq!(credential_for(&tenant, &actor), None);
        })
        .await;
        assert_eq!(credential_for(&tenant, &actor), None);
    }

    #[tokio::test]
    async fn expired_authenticated_scope_rejects_matching_lookups_without_fallback() {
        for kind in [
            AuthPrincipalKind::DirectUser,
            AuthPrincipalKind::DelegatedUser,
            AuthPrincipalKind::Service,
        ] {
            let tenant = Uuid::new_v4();
            let actor = Uuid::new_v4();
            let mut scope = RbacRequestScope::new(
                tenant,
                actor,
                vec![Permission::USERS_MANAGE],
                UserRole::Admin,
            );
            scope.credential = Some(RequestCredentialAuthority {
                principal_kind: kind,
                session_id: Uuid::new_v4(),
                expires_at: Utc::now() - chrono::Duration::seconds(1),
                recovery_revision: 1,
                oauth: (kind != AuthPrincipalKind::DirectUser).then(|| OAuthCredentialEvidence {
                    registration_id: Uuid::new_v4(),
                    app_id: Uuid::new_v4(),
                    client_id: Uuid::new_v4(),
                    token_hash: "digest".into(),
                    issued_at: Utc::now() - chrono::Duration::minutes(1),
                    consent_granted_at: None,
                    scopes: vec!["users:manage".into()],
                }),
            });
            with_rbac_request_scope(Some(scope), async {
                assert!(permissions_for(&tenant, &actor).is_none());
                assert!(role_for(&tenant, &actor).is_none());
                assert!(credential_for(&tenant, &actor).is_none());
                assert!(bind_admin_context(tenant, actor, kind, None).is_err());
                assert!(CapturedDirectRequestScope::capture(tenant, actor).is_none());
                assert!(matches!(
                    ensure_scope_not_invalidated(&tenant, &actor),
                    Err(crate::error::Error::Cache(_))
                ));
                assert!(ensure_scope_not_invalidated(&tenant, &Uuid::new_v4()).is_ok());
                assert!(ensure_scope_not_invalidated(&Uuid::new_v4(), &actor).is_ok());
                let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
                use crate::services::rbac_service::RbacService;
                assert!(matches!(
                    RbacService::has_permission(&db, &tenant, &actor, &Permission::USERS_READ)
                        .await,
                    Err(crate::error::Error::Cache(_))
                ));
                assert!(matches!(
                    RbacService::get_user_permissions(&db, &tenant, &actor).await,
                    Err(crate::error::Error::Cache(_))
                ));
                assert!(matches!(
                    RbacService::get_user_role(&db, &tenant, &actor).await,
                    Err(crate::error::Error::Cache(_))
                ));
            })
            .await;
        }
    }

    #[tokio::test]
    async fn explicit_admin_credential_rejects_substitution_grant_only_and_nested_absence() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let mut scope = RbacRequestScope::new(
            tenant,
            actor,
            vec![Permission::USERS_MANAGE],
            UserRole::Admin,
        );
        scope.credential = Some(RequestCredentialAuthority {
            principal_kind: AuthPrincipalKind::DirectUser,
            session_id: Uuid::new_v4(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            recovery_revision: 1,
            oauth: None,
        });
        with_rbac_request_scope(Some(scope), async {
            let context = bind_admin_context(
                tenant,
                actor,
                AuthPrincipalKind::DirectUser,
                Some("en".into()),
            )
            .unwrap();
            assert!(credential_for_admin(&context).unwrap().is_some());
            let mut wrong = context.clone();
            if let CredentialAuthority::DirectSession { session_id, .. } =
                &mut wrong.credential_authority
            {
                *session_id = Uuid::new_v4();
            }
            assert!(matches!(
                credential_for_admin(&wrong),
                Err(AuthAdminMutationError::Unauthorized)
            ));
            wrong = context.clone();
            wrong.principal_kind = Some(AuthPrincipalKind::Service);
            assert!(credential_for_admin(&wrong).is_err());
            wrong = context.clone();
            wrong.credential_authority = CredentialAuthority::TrustedInternal;
            assert!(credential_for_admin(&wrong).is_err());
            with_rbac_request_scope(None, async {
                assert!(permissions_for(&tenant, &actor).is_none());
                assert!(credential_for_admin(&context).is_err());
            })
            .await;
            let grant_only = RbacRequestScope::new(
                tenant,
                actor,
                vec![Permission::USERS_MANAGE],
                UserRole::Admin,
            );
            with_rbac_request_scope(Some(grant_only), async {
                assert!(credential_for_admin(&context).is_err());
                assert!(
                    bind_admin_context(tenant, actor, AuthPrincipalKind::DirectUser, None).is_err()
                );
            })
            .await;
            assert!(credential_for_admin(&context).is_ok());
            invalidate_current_rbac_request_scope_for_all();
            assert!(credential_for_admin(&context).is_err());
        })
        .await;
    }

    fn direct_capture_fixture() -> RbacRequestScope {
        let mut scope = RbacRequestScope::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            vec![Permission::MODULES_MANAGE],
            UserRole::Admin,
        );
        scope.credential = Some(RequestCredentialAuthority {
            principal_kind: AuthPrincipalKind::DirectUser,
            session_id: Uuid::new_v4(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            recovery_revision: 1,
            oauth: None,
        });
        scope
    }

    #[tokio::test]
    async fn native_identity_uses_only_the_current_live_direct_scope() {
        let mut scope = direct_capture_fixture();
        let expected = Some((scope.tenant_id, scope.actor_id));
        assert_eq!(current_direct_user_identity(), None);
        with_rbac_request_scope(Some(scope.clone()), async {
            assert_eq!(current_direct_user_identity(), expected);
            with_rbac_request_scope(None, async {
                assert_eq!(current_direct_user_identity(), None);
            })
            .await;
            assert_eq!(current_direct_user_identity(), expected);
            invalidate_current_rbac_request_scope_for_all();
            assert_eq!(current_direct_user_identity(), None);
        })
        .await;
        scope.credential.as_mut().unwrap().principal_kind = AuthPrincipalKind::DelegatedUser;
        with_rbac_request_scope(Some(scope), async {
            assert_eq!(current_direct_user_identity(), None);
        })
        .await;
    }

    #[tokio::test]
    async fn completed_request_revokes_capture_without_invalidating_outer_scope() {
        let outer = direct_capture_fixture();
        let inner = direct_capture_fixture();
        let (outer_tenant, outer_actor) = (outer.tenant_id, outer.actor_id);
        let (tenant, actor) = (inner.tenant_id, inner.actor_id);

        let outer_capture = with_rbac_request_scope(Some(outer), async {
            let outer_capture =
                CapturedDirectRequestScope::capture(outer_tenant, outer_actor).unwrap();
            let capture = with_rbac_request_scope(Some(inner), async {
                let capture = CapturedDirectRequestScope::capture(tenant, actor).unwrap();
                assert!(capture.is_valid());
                with_rbac_request_scope(None, async {
                    assert!(permissions_for(&tenant, &actor).is_none());
                })
                .await;
                assert!(
                    capture.is_valid(),
                    "anonymous masking must not revoke the owner"
                );
                capture
            })
            .await;
            assert!(!capture.is_valid());
            capture
                .run(async {
                    assert!(checked_permissions_for(&tenant, &actor).is_err());
                })
                .await;
            assert!(outer_capture.is_valid());
            assert!(permissions_for(&outer_tenant, &outer_actor).is_some());
            outer_capture
        })
        .await;
        assert!(!outer_capture.is_valid());
    }

    #[tokio::test]
    async fn cancelled_request_revokes_capture_in_detached_task() {
        let scope = direct_capture_fixture();
        let (tenant, actor) = (scope.tenant_id, scope.actor_id);
        let (captured_tx, captured_rx) = tokio::sync::oneshot::channel();
        let request = tokio::spawn(with_rbac_request_scope(Some(scope), async move {
            let capture = CapturedDirectRequestScope::capture(tenant, actor).unwrap();
            assert!(captured_tx.send(capture).is_ok());
            std::future::pending::<()>().await;
        }));
        let captured = captured_rx.await.unwrap();
        assert!(captured.is_valid());
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        assert!(!captured.is_valid());
        tokio::spawn(async move {
            captured
                .run(async {
                    assert!(checked_permissions_for(&tenant, &actor).is_err());
                    assert!(ensure_scope_not_invalidated(&tenant, &actor).is_err());
                    assert!(CapturedDirectRequestScope::capture(tenant, actor).is_none());
                })
                .await;
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn websocket_scope_preserves_terminal_invalidation_across_cancelled_polls() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let mut scope = RbacRequestScope::new(
            tenant,
            actor,
            vec![Permission::MODULES_MANAGE],
            UserRole::Admin,
        );
        scope.credential = Some(RequestCredentialAuthority {
            principal_kind: AuthPrincipalKind::DirectUser,
            session_id: Uuid::new_v4(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            recovery_revision: 1,
            oauth: None,
        });
        let connection = OwnedRbacRequestScope::new(scope.clone());
        let captured = with_owned_rbac_scope(Some(&connection), async {
            assert!(permissions_for(&tenant, &actor).is_some());
            CapturedDirectRequestScope::capture(tenant, actor).unwrap()
        })
        .await;
        assert!(permissions_for(&tenant, &actor).is_none());
        assert!(connection.matches_valid(&scope));

        // The stream's next() future can be cancelled by an interval tick
        // after a resolver has already invalidated the active snapshot.
        {
            let poll = with_owned_rbac_scope(Some(&connection), async {
                invalidate_current_rbac_request_scope(&tenant, &actor);
                std::future::pending::<()>().await;
            });
            tokio::pin!(poll);
            assert!(futures_util::poll!(poll.as_mut()).is_pending());
        }
        assert!(!connection.matches_valid(&scope));
        assert!(!captured.is_valid());
        with_owned_rbac_scope(Some(&connection), async {
            assert!(checked_permissions_for(&tenant, &actor).is_err());
            assert!(ensure_scope_not_invalidated(&tenant, &actor).is_err());
        })
        .await;
        assert!(permissions_for(&tenant, &actor).is_none());
    }

    #[tokio::test]
    async fn websocket_scope_drop_revokes_captured_callbacks() {
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let mut scope = RbacRequestScope::new(
            tenant,
            actor,
            vec![Permission::MODULES_MANAGE],
            UserRole::Admin,
        );
        scope.credential = Some(RequestCredentialAuthority {
            principal_kind: AuthPrincipalKind::DirectUser,
            session_id: Uuid::new_v4(),
            expires_at: Utc::now() + chrono::Duration::minutes(5),
            recovery_revision: 1,
            oauth: None,
        });
        let connection = OwnedRbacRequestScope::new(scope);
        let captured = with_owned_rbac_scope(Some(&connection), async {
            CapturedDirectRequestScope::capture(tenant, actor).unwrap()
        })
        .await;
        assert!(captured.is_valid());
        drop(connection);
        assert!(!captured.is_valid());
        tokio::spawn(async move {
            captured
                .run(async {
                    assert!(checked_permissions_for(&tenant, &actor).is_err());
                })
                .await;
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn artifact_runtime_rejects_non_direct_and_unbound_credentials() {
        use crate::services::artifact_binding::require_artifact_direct_credential;
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let make_scope = || {
            RbacRequestScope::new(
                tenant,
                actor,
                vec![Permission::MODULES_MANAGE],
                UserRole::Admin,
            )
        };
        assert!(require_artifact_direct_credential(tenant, actor).is_err());
        with_rbac_request_scope(Some(make_scope()), async {
            assert!(require_artifact_direct_credential(tenant, actor).is_err());
        })
        .await;
        for kind in [
            AuthPrincipalKind::DirectUser,
            AuthPrincipalKind::DelegatedUser,
            AuthPrincipalKind::Service,
        ] {
            let mut scope = make_scope();
            let oauth = (kind != AuthPrincipalKind::DirectUser).then(|| OAuthCredentialEvidence {
                registration_id: Uuid::new_v4(),
                app_id: Uuid::new_v4(),
                client_id: Uuid::new_v4(),
                token_hash: "digest".into(),
                issued_at: Utc::now(),
                consent_granted_at: None,
                scopes: vec!["modules:manage".into()],
            });
            scope.credential = Some(RequestCredentialAuthority {
                principal_kind: kind,
                session_id: if oauth.is_some() {
                    Uuid::nil()
                } else {
                    Uuid::new_v4()
                },
                expires_at: Utc::now() + chrono::Duration::minutes(5),
                recovery_revision: 1,
                oauth,
            });
            with_rbac_request_scope(Some(scope), async {
                assert_eq!(
                    require_artifact_direct_credential(tenant, actor).is_ok(),
                    kind == AuthPrincipalKind::DirectUser
                );
                assert!(require_artifact_direct_credential(tenant, Uuid::new_v4()).is_err());
                let capture = CapturedDirectRequestScope::capture(tenant, actor);
                assert_eq!(capture.is_some(), kind == AuthPrincipalKind::DirectUser);
                assert!(CapturedDirectRequestScope::capture(Uuid::new_v4(), actor).is_none());
                if let Some(capture) = capture.as_ref() {
                    let child = capture.clone();
                    tokio::spawn(async move {
                        assert!(require_artifact_direct_credential(tenant, actor).is_err());
                        child
                            .run(async {
                                assert!(require_artifact_direct_credential(tenant, actor).is_ok());
                            })
                            .await;
                        assert!(require_artifact_direct_credential(tenant, actor).is_err());
                    })
                    .await
                    .unwrap();
                }
                invalidate_current_rbac_request_scope(&tenant, &actor);
                assert!(require_artifact_direct_credential(tenant, actor).is_err());
                if let Some(capture) = capture {
                    assert!(!capture.is_valid());
                    capture
                        .run(async {
                            assert!(require_artifact_direct_credential(tenant, actor).is_err());
                        })
                        .await;
                }
            })
            .await;
        }
    }

    #[test]
    fn snapshots_canonicalize_permission_order() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let first = RbacRequestScope::new(
            tenant_id,
            actor_id,
            vec![Permission::USERS_LIST, Permission::USERS_READ],
            UserRole::Admin,
        );
        let second = RbacRequestScope::new(
            tenant_id,
            actor_id,
            vec![Permission::USERS_READ, Permission::USERS_LIST],
            UserRole::Admin,
        );

        assert_eq!(first, second);
    }

    #[test]
    fn snapshots_detect_permission_or_role_drift() {
        let tenant_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();
        let baseline = RbacRequestScope::new(
            tenant_id,
            actor_id,
            vec![Permission::USERS_READ],
            UserRole::Admin,
        );
        let changed_permissions = RbacRequestScope::new(
            tenant_id,
            actor_id,
            vec![Permission::USERS_LIST],
            UserRole::Admin,
        );
        let changed_role = RbacRequestScope::new(
            tenant_id,
            actor_id,
            vec![Permission::USERS_READ],
            UserRole::Manager,
        );

        assert_ne!(baseline, changed_permissions);
        assert_ne!(baseline, changed_role);
    }
}
