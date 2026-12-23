use crate::auth::decode_access_token;
use crate::context::{TenantContextExt, infer_user_role_from_permissions};
use crate::models::{
    oauth_apps::{self, Entity as OAuthApps},
    oauth_consents::Entity as OAuthConsents,
    oauth_tokens::{self, Entity as OAuthTokens},
    sessions::{Entity as Sessions, read_live_direct_session},
    tenants,
    users::{self, Entity as Users},
};
use crate::services::rbac_module_availability::RequestModulePolicyAuthority;
use crate::services::rbac_service::RbacService;
use axum::{
    extract::{FromRef, FromRequestParts},
    http::{StatusCode, request::Parts},
};
use axum_extra::{
    TypedHeader,
    headers::{Authorization, authorization::Bearer},
};
use rustok_api::{
    AuthPrincipalKind, Permission,
    context::{oauth_scope_list_is_bounded, restrict_permissions_to_scopes, scope_matches},
};
use rustok_core::{SecurityActorKind, UserRole};
use sea_orm::{
    AccessMode, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection, EntityTrait,
    IsolationLevel, QueryFilter, TransactionTrait,
};
use tracing::warn;

use crate::services::server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext};

const AUTHORIZATION_CODE_GRANT_TYPE: &str = "authorization_code";
const CLIENT_CREDENTIALS_GRANT_TYPE: &str = "client_credentials";

#[derive(Clone, Debug)]
pub struct CurrentUser {
    pub user: users::Model,
    pub session_id: uuid::Uuid,
    pub permissions: Vec<Permission>,
    pub inferred_role: UserRole,
    pub actor_kind: SecurityActorKind,
    pub principal_kind: AuthPrincipalKind,
    pub client_id: Option<uuid::Uuid>,
    pub scopes: Vec<String>,
    pub grant_type: String,
    /// Effective access deadline: the earlier of the signed JWT and durable credential.
    pub access_token_expires_at: chrono::DateTime<chrono::Utc>,
    /// Process-local RBAC epoch sampled before resolving persisted authority.
    pub(crate) rbac_epoch: u64,
    /// Original coherent membership and role-grant revisions for human principals.
    pub(crate) static_authority_revision:
        Option<std::sync::Arc<rustok_rbac::StaticActorAuthorityRevision>>,
    pub(crate) oauth_credential:
        Option<crate::services::rbac_request_scope::OAuthCredentialEvidence>,
    pub(crate) module_policy_authority: Option<std::sync::Arc<RequestModulePolicyAuthority>>,
}

impl CurrentUser {
    pub(crate) fn oauth_app_id(&self) -> Option<uuid::Uuid> {
        self.oauth_credential
            .as_ref()
            .map(|credential| credential.app_id)
    }

    pub fn security_context(&self) -> rustok_core::SecurityContext {
        match self.actor_kind {
            SecurityActorKind::Service => rustok_core::SecurityContext::service(
                self.inferred_role.clone(),
                self.permissions.iter().copied(),
            ),
            _ => rustok_core::SecurityContext::from_permissions(
                self.inferred_role.clone(),
                Some(self.user.id),
                self.permissions.iter().copied(),
            ),
        }
    }
}

/// A request-local admission is not a cache or a new credential. Only the
/// host middleware publishes it, after its route-specific principal checks.
#[derive(Clone)]
pub(crate) enum HttpUserAdmission {
    Anonymous,
    Authenticated {
        user: std::sync::Arc<CurrentUser>,
        authorization_digest: [u8; 32],
        tenant_context_id: Option<uuid::Uuid>,
    },
}

fn authorization_digest(parts: &Parts) -> Option<[u8; 32]> {
    use sha2::{Digest, Sha256};
    parts
        .headers
        .get(axum::http::header::AUTHORIZATION)
        .map(|value| Sha256::digest(value.as_bytes()).into())
}

impl HttpUserAdmission {
    pub(crate) fn authenticated(parts: &Parts, user: CurrentUser) -> Option<Self> {
        Some(Self::Authenticated {
            user: std::sync::Arc::new(user),
            authorization_digest: authorization_digest(parts)?,
            tenant_context_id: parts.tenant_context().map(|tenant| tenant.id),
        })
    }

    pub(crate) fn current_user(&self) -> Option<&CurrentUser> {
        match self {
            Self::Authenticated { user, .. } => Some(user.as_ref()),
            Self::Anonymous => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn authenticated_for_test(user: CurrentUser) -> Self {
        let tenant_context_id = Some(user.user.tenant_id);
        Self::Authenticated {
            user: std::sync::Arc::new(user),
            authorization_digest: [0_u8; 32],
            tenant_context_id,
        }
    }
}

/// Authenticated WebSocket authority, retained only for the connection lifetime.
/// Every revalidation re-resolves the signed credential against current storage
/// and compares the effective authority with the original request snapshot.
#[derive(Clone)]
pub(crate) struct WebSocketAuthLease {
    tenant_id: uuid::Uuid,
    access_token: String,
    initial_scope: crate::services::rbac_request_scope::RbacRequestScope,
    expires_at: chrono::DateTime<chrono::Utc>,
    monotonic_deadline: std::time::Instant,
    expired: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WebSocketAuthLeaseError {
    Expired,
    ResolutionFailed,
    TimedOut,
    AuthorityChanged,
}

impl WebSocketAuthLease {
    pub(crate) fn new(access_token: String, current_user: &CurrentUser) -> Self {
        let started = std::time::Instant::now();
        let remaining = (current_user.access_token_expires_at - chrono::Utc::now())
            .to_std()
            .unwrap_or_default();
        Self {
            tenant_id: current_user.user.tenant_id,
            access_token,
            initial_scope: crate::services::rbac_request_scope::RbacRequestScope::authenticated(
                current_user,
                current_user.access_token_expires_at,
            ),
            expires_at: current_user.access_token_expires_at,
            monotonic_deadline: started.checked_add(remaining).unwrap_or(started),
            expired: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Time remaining until expiry; zero means no further data may be sent.
    pub(crate) fn remaining(&self) -> std::time::Duration {
        if rustok_auth::application_clock::check_local().is_err() {
            self.expired
                .store(true, std::sync::atomic::Ordering::Release);
            return std::time::Duration::ZERO;
        }
        self.remaining_at(chrono::Utc::now(), std::time::Instant::now())
    }

    fn remaining_at(
        &self,
        wall: chrono::DateTime<chrono::Utc>,
        mono: std::time::Instant,
    ) -> std::time::Duration {
        use std::sync::atomic::Ordering;
        let remaining = (self.expires_at - wall)
            .to_std()
            .unwrap_or_default()
            .min(self.monotonic_deadline.saturating_duration_since(mono));
        if remaining.is_zero() {
            self.expired.store(true, Ordering::Release);
        }
        if self.expired.load(Ordering::Acquire) {
            std::time::Duration::ZERO
        } else {
            remaining
        }
    }

    pub(crate) fn ensure_local_authority(
        &self,
        auth_runtime: &ServerAuthRuntime,
    ) -> Result<(), WebSocketAuthLeaseError> {
        if self.remaining().is_zero() {
            return Err(WebSocketAuthLeaseError::Expired);
        }
        if !self.initial_scope.epoch_is_current() {
            return Err(WebSocketAuthLeaseError::AuthorityChanged);
        }
        let config = auth_runtime
            .auth_config()
            .ok_or(WebSocketAuthLeaseError::ResolutionFailed)?;
        decode_access_token(config, &self.access_token)
            .map_err(|_| WebSocketAuthLeaseError::ResolutionFailed)?;
        if self.remaining().is_zero() {
            return Err(WebSocketAuthLeaseError::Expired);
        }
        if !self.initial_scope.epoch_is_current() {
            return Err(WebSocketAuthLeaseError::AuthorityChanged);
        }
        Ok(())
    }

    pub(crate) async fn revalidate(
        &self,
        auth_runtime: &ServerAuthRuntime,
    ) -> Result<crate::services::rbac_request_scope::RbacRequestScope, WebSocketAuthLeaseError>
    {
        let remaining = self.remaining();
        if remaining.is_zero() {
            return Err(WebSocketAuthLeaseError::Expired);
        }
        let lookup_timeout = remaining.min(std::time::Duration::from_secs(5));
        let user = tokio::time::timeout(lookup_timeout, async {
            resolve_current_user_from_access_token_with_policy(
                auth_runtime,
                self.tenant_id,
                &self.access_token,
                false,
            )
            .await
            .map_err(|_| ())
        })
        .await
        .map_err(|_| {
            if self.remaining().is_zero() {
                WebSocketAuthLeaseError::Expired
            } else {
                WebSocketAuthLeaseError::TimedOut
            }
        })?
        .map_err(|_| WebSocketAuthLeaseError::ResolutionFailed)?;
        // A slow authority lookup must not extend the original credential lifetime.
        self.ensure_local_authority(auth_runtime)?;
        // A shortened durable deadline invalidates the original lease, even
        // if the effective permissions have not changed. A later deadline
        // never extends an already admitted connection.
        if user.access_token_expires_at < self.expires_at {
            return Err(WebSocketAuthLeaseError::AuthorityChanged);
        }
        let scope = crate::services::rbac_request_scope::RbacRequestScope::authenticated(
            &user,
            self.expires_at,
        );
        if scope != self.initial_scope {
            return Err(WebSocketAuthLeaseError::AuthorityChanged);
        }
        Ok(scope)
    }
}

fn classify_access_token_claims(
    claims: &crate::auth::Claims,
) -> Result<AuthPrincipalKind, (StatusCode, &'static str)> {
    AuthPrincipalKind::from_authenticated_facts(
        &claims.grant_type,
        claims.client_id,
        claims.session_id,
    )
    .ok_or((
        StatusCode::UNAUTHORIZED,
        "Invalid token subject or grant invariants",
    ))
}

pub(crate) fn validate_oauth_token_scopes(
    app: &oauth_apps::Model,
    token_scopes: &[String],
) -> Result<(), (StatusCode, &'static str)> {
    let allowed_scopes = app.decoded_scopes().map_err(|_| {
        (
            StatusCode::UNAUTHORIZED,
            "Stored OAuth app scopes are invalid",
        )
    })?;
    if oauth_scope_list_is_bounded(&allowed_scopes)
        && oauth_scope_list_is_bounded(token_scopes)
        && token_scopes
            .iter()
            .all(|scope| scope_matches(&allowed_scopes, scope))
    {
        return Ok(());
    }

    Err((
        StatusCode::UNAUTHORIZED,
        "OAuth token scopes are no longer allowed",
    ))
}

pub(crate) async fn validate_active_user_consent(
    db: &impl ConnectionTrait,
    app: &oauth_apps::Model,
    tenant_id: uuid::Uuid,
    user_id: uuid::Uuid,
    token_scopes: &[String],
    token_consent_granted_at: Option<sea_orm::prelude::DateTimeWithTimeZone>,
    authorization_code_id: Option<uuid::Uuid>,
) -> Result<(), (StatusCode, &'static str)> {
    if !app.requires_user_consent() {
        return Ok(());
    }

    let consent = OAuthConsents::find_active_consent(db, app.id, user_id, tenant_id)
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?
        .ok_or((StatusCode::UNAUTHORIZED, "OAuth consent revoked or missing"))?;
    if token_consent_granted_at != Some(consent.granted_at)
        || !OAuthConsents::matches_consumed_code_generation(
            db,
            authorization_code_id,
            consent.id,
            app.id,
            user_id,
            tenant_id,
        )
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            "OAuth token predates the current consent epoch",
        ));
    }
    let consent_scopes = consent.scopes_list().map_err(|_| {
        (
            StatusCode::UNAUTHORIZED,
            "Stored OAuth consent scopes are invalid",
        )
    })?;
    if oauth_scope_list_is_bounded(&consent_scopes)
        && oauth_scope_list_is_bounded(token_scopes)
        && token_scopes
            .iter()
            .all(|scope| scope_matches(&consent_scopes, scope))
    {
        return Ok(());
    }

    Err((
        StatusCode::UNAUTHORIZED,
        "OAuth consent no longer covers token scopes",
    ))
}

/// Fail-closed registration fence for already-issued OAuth access JWTs.
/// The signed `jti` must name a live access row whose hash, client,
/// tenant, grant, subject, and exact issued scopes bind the credential.
/// Revoking that row (or its family) invalidates the JWT before TTL.
#[allow(clippy::too_many_arguments)]
async fn validate_oauth_access_token_registration(
    db: &DatabaseConnection,
    app_id: uuid::Uuid,
    tenant_id: uuid::Uuid,
    grant_type: &str,
    jti: Option<uuid::Uuid>,
    access_token: &str,
    expected_user_id: Option<uuid::Uuid>,
    expected_scopes: &[String],
) -> Result<oauth_tokens::Model, (StatusCode, &'static str)> {
    let jti = jti.ok_or((
        StatusCode::UNAUTHORIZED,
        "OAuth access token is not registered",
    ))?;
    let token_hash = crate::auth::hash_refresh_token(access_token);
    let now = rustok_auth::application_clock::admit_now(db)
        .await
        .map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Application database clock unavailable",
            )
        })?;
    read_live_oauth_registration(
        db,
        app_id,
        tenant_id,
        grant_type,
        jti,
        &token_hash,
        expected_user_id,
        expected_scopes,
        now,
    )
    .await
}

/// Shared storage predicate for initial JWT admission and subsequent
/// request-scope checks. The latter retains only the admitted digest.
#[allow(clippy::too_many_arguments)]
async fn read_live_oauth_registration(
    db: &impl ConnectionTrait,
    app_id: uuid::Uuid,
    tenant_id: uuid::Uuid,
    grant_type: &str,
    registration_id: uuid::Uuid,
    token_hash: &str,
    expected_user_id: Option<uuid::Uuid>,
    expected_scopes: &[String],
    now: chrono::DateTime<chrono::Utc>,
) -> Result<oauth_tokens::Model, (StatusCode, &'static str)> {
    let row = OAuthTokens::find_by_id(registration_id)
        .filter(oauth_tokens::Column::TokenHash.eq(token_hash))
        .filter(oauth_tokens::Column::AppId.eq(app_id))
        .filter(oauth_tokens::Column::TenantId.eq(tenant_id))
        .filter(oauth_tokens::Column::GrantType.eq(grant_type))
        .filter(oauth_tokens::Column::TokenKind.eq(oauth_tokens::TOKEN_KIND_ACCESS))
        .filter(oauth_tokens::Column::RevokedAt.is_null())
        .filter(oauth_tokens::Column::CreatedAt.lte(now))
        .filter(oauth_tokens::Column::ExpiresAt.gt(now))
        .one(db)
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?
        .ok_or((
            StatusCode::UNAUTHORIZED,
            "OAuth access token revoked or unknown",
        ))?;
    if row.user_id != expected_user_id {
        return Err((
            StatusCode::UNAUTHORIZED,
            "OAuth access token subject mismatch",
        ));
    }
    // Service credentials are not derived from an end-user authorization
    // code or consent. Apply this same invariant at admission and revalidation.
    if grant_type == CLIENT_CREDENTIALS_GRANT_TYPE
        && (row.authorization_code_id.is_some() || row.consent_granted_at.is_some())
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            "OAuth service registration has delegated authority",
        ));
    }
    let registered_scopes = row.decoded_scopes().map_err(|_| {
        (
            StatusCode::UNAUTHORIZED,
            "Stored OAuth access token scopes are invalid",
        )
    })?;
    if registered_scopes.as_slice() != expected_scopes {
        return Err((
            StatusCode::UNAUTHORIZED,
            "OAuth access token scopes mismatch",
        ));
    }
    Ok(row)
}

async fn resolve_active_oauth_app(
    db: &impl ConnectionTrait,
    tenant_id: uuid::Uuid,
    client_id: uuid::Uuid,
    required_grant_type: &'static str,
    token_scopes: &[String],
) -> Result<oauth_apps::Model, (StatusCode, &'static str)> {
    let app = OAuthApps::find_active_security_by_client_id_scoped(db, tenant_id, client_id)
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?
        .ok_or((StatusCode::UNAUTHORIZED, "OAuth app not found or inactive"))?;

    if !app.supports_grant_type(required_grant_type) {
        return Err((
            StatusCode::UNAUTHORIZED,
            "OAuth grant is no longer allowed for this app",
        ));
    }

    validate_oauth_token_scopes(&app, token_scopes)?;

    Ok(app)
}

fn filter_available_permissions(
    permissions: Vec<Permission>,
    availability: Option<rustok_rbac::PermissionAvailability>,
) -> Vec<Permission> {
    match availability {
        Some(availability) => availability.active_permissions(&permissions),
        None => permissions,
    }
}

async fn active_permissions_for_tenant(
    ctx: &ServerRuntimeContext,
    tenant_id: uuid::Uuid,
    principal_id: uuid::Uuid,
    permissions: Vec<Permission>,
    initialize: bool,
) -> Result<
    (
        Vec<Permission>,
        Option<std::sync::Arc<RequestModulePolicyAuthority>>,
    ),
    (StatusCode, &'static str),
> {
    let authority =
        crate::services::rbac_module_availability::authoritative_permission_availability_for(
            ctx, tenant_id, initialize,
        )
        .await
        .map_err(|error| {
            tracing::error!(
                %error,
                tenant_id = %tenant_id,
                principal_id = %principal_id,
                "RBAC module availability resolution failed"
            );
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Module policy unavailable",
            )
        })?;
    let active = filter_available_permissions(
        permissions,
        authority
            .as_ref()
            .map(|policy| policy.availability().clone()),
    );
    Ok((active, authority))
}

async fn resolve_service_token_permissions(
    ctx: &ServerRuntimeContext,
    tenant_id: uuid::Uuid,
    subject_id: uuid::Uuid,
    client_id: uuid::Uuid,
    claimed_role: &UserRole,
    token_scopes: &[String],
    access_token: &str,
    jti: Option<uuid::Uuid>,
    initialize_policy: bool,
) -> Result<
    (
        Vec<Permission>,
        UserRole,
        chrono::DateTime<chrono::Utc>,
        crate::services::rbac_request_scope::OAuthCredentialEvidence,
        Option<std::sync::Arc<RequestModulePolicyAuthority>>,
    ),
    (StatusCode, &'static str),
> {
    let db = ctx.db();
    let app = resolve_active_oauth_app(
        db,
        tenant_id,
        client_id,
        CLIENT_CREDENTIALS_GRANT_TYPE,
        token_scopes,
    )
    .await?;

    if app.id != subject_id {
        return Err((
            StatusCode::UNAUTHORIZED,
            "OAuth service token subject mismatch",
        ));
    }

    let access_row = validate_oauth_access_token_registration(
        db,
        app.id,
        tenant_id,
        CLIENT_CREDENTIALS_GRANT_TYPE,
        jti,
        access_token,
        None,
        token_scopes,
    )
    .await?;

    let granted_permissions = app.parsed_granted_permissions().map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "OAuth app permissions are invalid",
        )
    })?;
    let effective_permissions = restrict_permissions_to_scopes(&granted_permissions, token_scopes);
    let (effective_permissions, module_policy_authority) = active_permissions_for_tenant(
        ctx,
        tenant_id,
        client_id,
        effective_permissions,
        initialize_policy,
    )
    .await?;
    let inferred_role = infer_user_role_from_permissions(&effective_permissions);
    if claimed_role != &inferred_role {
        RbacService::record_claim_role_mismatch();
        warn!(
            client_id = %client_id,
            tenant_id = %tenant_id,
            claimed_role = %claimed_role,
            inferred_role = %inferred_role,
            "rbac_claim_role_mismatch"
        );
    }

    Ok((
        effective_permissions,
        inferred_role,
        access_row.expires_at.with_timezone(&chrono::Utc),
        crate::services::rbac_request_scope::oauth_credential_from_registration(
            &access_row,
            client_id,
            token_scopes,
        ),
        module_policy_authority,
    ))
}

/// Keep an owner-verified terminal direct session distinct from other HTTP
/// authentication failures. The public extractors retain their status contract.
#[derive(Debug)]
pub(crate) enum HttpUserResolutionError {
    Other(StatusCode, &'static str),
    DirectSessionUnavailable(&'static str),
    RbacEpochChanged,
}

impl HttpUserResolutionError {
    pub(crate) fn into_status(self) -> (StatusCode, &'static str) {
        match self {
            Self::Other(status, message) => (status, message),
            Self::DirectSessionUnavailable(message) => (StatusCode::UNAUTHORIZED, message),
            Self::RbacEpochChanged => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Request authority is temporarily unavailable",
            ),
        }
    }
}

impl From<(StatusCode, &'static str)> for HttpUserResolutionError {
    fn from((status, message): (StatusCode, &'static str)) -> Self {
        Self::Other(status, message)
    }
}

pub(crate) async fn resolve_current_user<S>(
    parts: &mut Parts,
    state: &S,
) -> Result<CurrentUser, (StatusCode, &'static str)>
where
    S: Send + Sync,
    ServerAuthRuntime: FromRef<S>,
{
    resolve_current_user_with_admission(parts, state)
        .await
        .map_err(HttpUserResolutionError::into_status)
}

pub(crate) async fn resolve_current_user_with_admission<S>(
    parts: &mut Parts,
    state: &S,
) -> Result<CurrentUser, HttpUserResolutionError>
where
    S: Send + Sync,
    ServerAuthRuntime: FromRef<S>,
{
    // This extractor is also used independently of the optional auth
    // middleware. Reject ambiguous credentials at the extraction boundary.
    if parts
        .headers
        .get_all(axum::http::header::AUTHORIZATION)
        .iter()
        .nth(1)
        .is_some()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "Multiple Authorization headers are not allowed",
        )
            .into());
    }
    let auth_runtime = ServerAuthRuntime::from_ref(state);

    if let Some(admission) = parts.extensions.get::<HttpUserAdmission>().cloned() {
        return resolve_admitted_http_user(parts, state, &auth_runtime, admission)
            .await
            .map_err(Into::into);
    }
    // A partially lost middleware publication must not fall through to a
    // fresh credential resolution. Standalone extractors retain their old
    // contract when no host admission marker was ever installed.
    if parts
        .extensions
        .get::<crate::middleware::auth_context::AdmittedHttpRbacScope>()
        .is_some()
    {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "Request authority is temporarily unavailable",
        )
            .into());
    }

    let tenant_id = parts
        .tenant_context()
        .ok_or((StatusCode::INTERNAL_SERVER_ERROR, "Tenant context missing"))?
        .id;

    let TypedHeader(Authorization(bearer)) =
        TypedHeader::<Authorization<Bearer>>::from_request_parts(parts, state)
            .await
            .map_err(|_| (StatusCode::UNAUTHORIZED, "Missing or invalid token"))?;

    resolve_fresh_access_token(&auth_runtime, tenant_id, bearer.token()).await
}

/// The canonical native server-function route must never use standalone
/// extractor fallback. Module functions may read AuthContext directly, so
/// bind and revalidate the original admission before dispatching any of them.
pub(crate) async fn validate_native_http_admission(
    parts: &mut Parts,
    runtime: &ServerAuthRuntime,
) -> Result<bool, (StatusCode, &'static str)> {
    use crate::middleware::auth_context::AdmittedHttpRbacScope;
    use rustok_api::context::{AuthContextExtension, AuthPrincipalContextExtension};

    let unavailable = (
        StatusCode::SERVICE_UNAVAILABLE,
        "Request authority is temporarily unavailable",
    );
    match parts.extensions.get::<HttpUserAdmission>() {
        Some(HttpUserAdmission::Authenticated { .. }) => {
            resolve_current_user(parts, runtime).await?;
            Ok(true)
        }
        Some(HttpUserAdmission::Anonymous) => {
            if parts
                .headers
                .contains_key(axum::http::header::AUTHORIZATION)
                || parts.extensions.get::<AdmittedHttpRbacScope>().is_some()
                || parts.extensions.get::<AuthContextExtension>().is_some()
                || parts
                    .extensions
                    .get::<AuthPrincipalContextExtension>()
                    .is_some()
            {
                return Err((StatusCode::UNAUTHORIZED, "Request credentials changed"));
            }
            Ok(false)
        }
        None => Err(unavailable),
    }
}

/// Reuse the original middleware admission for protected native HTTP reads,
/// including a final check before releasing any materialized result. Unlike
/// document resources this must stay on the admitting task; no new scope or
/// credential is minted if it is lost.
pub(crate) struct NativeHttpReadAuthority(pub(crate) ServerAuthRuntime);

impl rustok_api::request::NativeDocumentReadAuthority for NativeHttpReadAuthority {
    fn run<'a>(
        &'a self,
        mut parts: axum::http::request::Parts,
        read: rustok_api::request::NativeReadFuture<'a, ()>,
    ) -> rustok_api::request::NativeReadFuture<'a, Result<(), rustok_api::request::NativeReadError>>
    {
        Box::pin(async move {
            if !matches!(
                validate_native_http_admission(&mut parts, &self.0).await,
                Ok(true)
            ) {
                return Err(rustok_api::request::NativeReadError);
            }
            read.await;
            if !matches!(
                validate_native_http_admission(&mut parts, &self.0).await,
                Ok(true)
            ) {
                return Err(rustok_api::request::NativeReadError);
            }
            Ok(())
        })
    }
}

/// No second request or renewed grants: the original direct scope is shared
/// with the lifetime owner in HTTP admission. Resource futures may run on
/// independent Tokio tasks; only the exact admitted read is scoped.
#[cfg(any(feature = "embed-admin-hydrate", test))]
struct DocumentReadAuthority {
    scope: crate::services::rbac_request_scope::CapturedDirectRequestScope,
    auth: ServerAuthRuntime,
}

#[cfg(any(feature = "embed-admin-hydrate", test))]
impl rustok_api::request::NativeDocumentReadAuthority for DocumentReadAuthority {
    fn run<'a>(
        &'a self,
        mut parts: axum::http::request::Parts,
        read: rustok_api::request::NativeReadFuture<'a, ()>,
    ) -> rustok_api::request::NativeReadFuture<'a, Result<(), rustok_api::request::NativeReadError>>
    {
        Box::pin(rustok_api::with_host_authority_scope(
            None,
            self.scope.run(async move {
                if parts
                    .extensions
                    .get::<rustok_api::HostAuthorityContext>()
                    .is_some()
                    || !matches!(
                        validate_native_http_admission(&mut parts, &self.auth).await,
                        Ok(true)
                    )
                {
                    return Err(rustok_api::request::NativeReadError);
                }
                read.await;
                if !matches!(
                    validate_native_http_admission(&mut parts, &self.auth).await,
                    Ok(true)
                ) {
                    return Err(rustok_api::request::NativeReadError);
                }
                Ok(())
            }),
        ))
    }
}

/// Capture only the still-current, directly authenticated request. The
/// embedded document caller has already checked exact cookie/native
/// projection equality. Every later use repeats canonical native admission.
#[cfg(any(feature = "embed-admin-hydrate", test))]
pub(crate) fn capture_native_document_read_authority(
    current: &CurrentUser,
    auth: &ServerAuthRuntime,
) -> Option<rustok_api::request::NativeReadAuthority> {
    let scope = crate::services::rbac_request_scope::CapturedDirectRequestScope::capture(
        current.user.tenant_id,
        current.user.id,
    )?;
    Some(rustok_api::request::NativeReadAuthority::document(
        std::sync::Arc::new(DocumentReadAuthority {
            scope,
            auth: auth.clone(),
        }),
    ))
}

async fn resolve_admitted_http_user<S>(
    parts: &mut Parts,
    state: &S,
    auth_runtime: &ServerAuthRuntime,
    admission: HttpUserAdmission,
) -> Result<CurrentUser, (StatusCode, &'static str)>
where
    S: Send + Sync,
{
    use crate::middleware::auth_context::AdmittedHttpRbacScope;
    use crate::services::rbac_request_scope::{
        RbacRequestScope, ensure_http_graphql_scope_binding, ensure_scope_authority,
    };
    use rustok_api::context::{AuthContextExtension, AuthPrincipalContextExtension};

    let unavailable = (
        StatusCode::SERVICE_UNAVAILABLE,
        "Request authority is temporarily unavailable",
    );
    let HttpUserAdmission::Authenticated {
        user,
        authorization_digest: digest,
        tenant_context_id,
    } = admission
    else {
        return Err((StatusCode::UNAUTHORIZED, "Authentication required"));
    };
    if authorization_digest(parts) != Some(digest) {
        return Err((StatusCode::UNAUTHORIZED, "Request credentials changed"));
    }
    if parts.tenant_context().map(|tenant| tenant.id) != tenant_context_id
        || tenant_context_id.is_some_and(|id| id != user.user.tenant_id)
    {
        return Err((StatusCode::FORBIDDEN, "Request tenant changed"));
    }
    let scope = parts
        .extensions
        .get::<AdmittedHttpRbacScope>()
        .ok_or(unavailable)?
        .0
        .clone();
    let auth = parts
        .extensions
        .get::<AuthContextExtension>()
        .ok_or(unavailable)?
        .0
        .clone();
    let principal = parts
        .extensions
        .get::<AuthPrincipalContextExtension>()
        .ok_or(unavailable)?
        .0
        .kind;
    if scope != RbacRequestScope::authenticated(&user, user.access_token_expires_at)
        || principal != user.principal_kind
    {
        return Err(unavailable);
    }
    ensure_http_graphql_scope_binding(&scope, &auth, principal).map_err(|_| unavailable)?;

    // Preserve the fresh extractor's clock and signing-authority checks
    // without replacing the originally admitted user/grant snapshot.
    let TypedHeader(Authorization(bearer)) =
        TypedHeader::<Authorization<Bearer>>::from_request_parts(parts, state)
            .await
            .map_err(|_| (StatusCode::UNAUTHORIZED, "Missing or invalid token"))?;
    let config = auth_runtime.auth_config().ok_or(unavailable)?;
    let db = auth_runtime.runtime_ctx().db();
    rustok_auth::application_clock::admit_now(db)
        .await
        .map_err(|_| unavailable)?;
    let verify_signer = || {
        config.credential_now().map_err(|_| unavailable)?;
        decode_access_token(config, bearer.token())
            .map(|_| ())
            .map_err(|_| (StatusCode::UNAUTHORIZED, "Invalid token signature"))
    };
    verify_signer()?;
    ensure_scope_authority(Some(db), &scope.tenant_id, &scope.actor_id)
        .await
        .map_err(|_| unavailable)?;
    verify_signer()?;
    ensure_http_graphql_scope_binding(&scope, &auth, principal).map_err(|_| unavailable)?;
    Ok((*user).clone())
}

pub async fn resolve_current_user_from_access_token(
    ctx: &ServerAuthRuntime,
    tenant_id: uuid::Uuid,
    access_token: &str,
) -> Result<CurrentUser, (StatusCode, &'static str)> {
    resolve_fresh_access_token(ctx, tenant_id, access_token)
        .await
        .map_err(HttpUserResolutionError::into_status)
}

async fn resolve_fresh_access_token(
    ctx: &ServerAuthRuntime,
    tenant_id: uuid::Uuid,
    access_token: &str,
) -> Result<CurrentUser, HttpUserResolutionError> {
    retry_fresh_admission_after_rbac_invalidation(|| {
        resolve_current_user_from_access_token_with_policy(ctx, tenant_id, access_token, true)
    })
    .await
}

async fn retry_fresh_admission_after_rbac_invalidation<T, Attempt>(
    mut admit: impl FnMut() -> Attempt + Send,
) -> Result<T, HttpUserResolutionError>
where
    Attempt: std::future::Future<Output = Result<T, HttpUserResolutionError>> + Send,
{
    match admit().await {
        Err(HttpUserResolutionError::RbacEpochChanged) => {
            // No request scope or handler has started. Discard the whole
            // snapshot and re-read live credentials and grants, never rebase
            // old evidence onto the new epoch. Existing admissions cannot retry.
            tracing::debug!("Retrying fresh credential admission after RBAC invalidation");
            admit().await
        }
        result => result,
    }
}

/// An existing WebSocket lease must not bootstrap missing composition while
/// attempting to revalidate its original authority.
async fn resolve_current_user_from_access_token_with_policy(
    ctx: &ServerAuthRuntime,
    tenant_id: uuid::Uuid,
    access_token: &str,
    initialize_policy: bool,
) -> Result<CurrentUser, HttpUserResolutionError> {
    let auth_config = ctx.auth_config().ok_or((
        StatusCode::INTERNAL_SERVER_ERROR,
        "JWT secret not configured",
    ))?;
    let db = ctx.runtime_ctx().db();

    rustok_auth::application_clock::admit_now(db)
        .await
        .map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Application database clock unavailable",
            )
        })?;
    auth_config.credential_now().map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Credential authority unavailable",
        )
    })?;
    let claims = decode_access_token(auth_config, access_token)
        .map_err(|_| (StatusCode::UNAUTHORIZED, "Invalid token signature"))?;
    let expiry_seconds = i64::try_from(claims.exp)
        .map_err(|_| (StatusCode::UNAUTHORIZED, "Invalid token expiry"))?;
    let access_token_expires_at =
        chrono::DateTime::<chrono::Utc>::from_timestamp(expiry_seconds, 0)
            .ok_or((StatusCode::UNAUTHORIZED, "Invalid token expiry"))?;

    // INVARIANT: In-memory verification ensuring the decoded JWT token payload belongs to the requested tenant.
    if claims.tenant_id != tenant_id {
        return Err((StatusCode::FORBIDDEN, "Token belongs to another tenant").into());
    }

    let principal_kind = classify_access_token_claims(&claims)?;
    let authority_changed = (
        StatusCode::SERVICE_UNAVAILABLE,
        "Request authority is temporarily unavailable",
    );
    let rbac_epoch = crate::services::rbac_runtime::request_authority_epoch(tenant_id, claims.sub)
        .ok_or(authority_changed)?;
    let mut delegated_credential_issued_at = None;
    let mut oauth_credential = None;
    let mut static_authority_revision = None;
    let mut durable_credential_expires_at = access_token_expires_at;

    // Tenant middleware is intentionally bypassed on global operator routes,
    // and a cached tenant context may predate deactivation. Resolve the live
    // tenant at the common credential boundary for every principal kind.
    let tenant = crate::models::tenants::Entity::find_by_id(tenant_id)
        .one(db)
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?
        .ok_or((StatusCode::FORBIDDEN, "Tenant is unavailable"))?;
    if !tenant.is_active {
        return Err((StatusCode::FORBIDDEN, "Tenant is unavailable").into());
    }

    if principal_kind == AuthPrincipalKind::DirectUser {
        let session = Sessions::find_by_id(claims.session_id)
            .filter(crate::models::sessions::Column::TenantId.eq(tenant_id))
            .one(db)
            .await
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?
            .ok_or(HttpUserResolutionError::DirectSessionUnavailable(
                "Session not found",
            ))?;

        if session.user_id != claims.sub {
            return Err((StatusCode::UNAUTHORIZED, "Session subject mismatch").into());
        }

        // INVARIANT: In-memory check validating session activity and confirming database-scoped tenant identity.
        let now = rustok_auth::application_clock::admit_now(db)
            .await
            .map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Application database clock unavailable",
                )
            })?;
        if session.tenant_id != tenant_id {
            return Err((StatusCode::UNAUTHORIZED, "Session expired").into());
        }
        if !session.is_active_at(now) {
            if session.revoked_at.is_some() || session.effective_expires_at() <= now {
                return Err(HttpUserResolutionError::DirectSessionUnavailable(
                    "Session expired",
                ));
            }
            // A future creation time is not evidence the lineage is gone.
            return Err((StatusCode::UNAUTHORIZED, "Session expired").into());
        }
        durable_credential_expires_at = session.effective_expires_at();
    } else if principal_kind == AuthPrincipalKind::DelegatedUser {
        let client_id = claims.client_id.ok_or((
            StatusCode::UNAUTHORIZED,
            "OAuth user token is missing client_id",
        ))?;
        let app = resolve_active_oauth_app(
            db,
            tenant_id,
            client_id,
            AUTHORIZATION_CODE_GRANT_TYPE,
            &claims.scopes,
        )
        .await?;
        let access_row = validate_oauth_access_token_registration(
            db,
            app.id,
            tenant_id,
            AUTHORIZATION_CODE_GRANT_TYPE,
            claims.jti,
            access_token,
            Some(claims.sub),
            &claims.scopes,
        )
        .await?;
        // The durable registration row retains subsecond issuance time;
        // JWT NumericDate is whole seconds and can misorder a same-second
        // password change and token issuance.
        delegated_credential_issued_at = Some(access_row.created_at.with_timezone(&chrono::Utc));
        durable_credential_expires_at = access_row.expires_at.with_timezone(&chrono::Utc);
        oauth_credential = Some(
            crate::services::rbac_request_scope::oauth_credential_from_registration(
                &access_row,
                client_id,
                &claims.scopes,
            ),
        );
        validate_active_user_consent(
            db,
            &app,
            tenant_id,
            claims.sub,
            &claims.scopes,
            access_row.consent_granted_at,
            access_row.authorization_code_id,
        )
        .await?;
    }

    let (user, permissions, inferred_role, session_id, actor_kind, module_policy_authority) =
        match principal_kind {
            AuthPrincipalKind::DirectUser | AuthPrincipalKind::DelegatedUser => {
                let user = Users::find_by_id(claims.sub)
                    .filter(users::Column::TenantId.eq(tenant_id))
                    .one(db)
                    .await
                    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?
                    .ok_or((StatusCode::UNAUTHORIZED, "User not found"))?;

                // INVARIANT: In-memory verification confirming database-scoped user tenant identity.
                if user.tenant_id != tenant_id {
                    return Err((StatusCode::FORBIDDEN, "User belongs to another tenant").into());
                }

                if !user.is_active() {
                    return Err((StatusCode::FORBIDDEN, "User is inactive").into());
                }
                if ctx.runtime_ctx().settings().features.email_verification
                    && !user.is_email_verified()
                {
                    return Err((StatusCode::FORBIDDEN, "Email verification required").into());
                }

                if principal_kind == AuthPrincipalKind::DelegatedUser {
                    let issued_at = delegated_credential_issued_at.ok_or((
                        StatusCode::UNAUTHORIZED,
                        "OAuth access token is not registered",
                    ))?;
                    if user.rejects_delegated_token_issued_at(issued_at) {
                        return Err((
                            StatusCode::UNAUTHORIZED,
                            "OAuth token predates the current credential state",
                        )
                            .into());
                    }
                }

                static_authority_revision =
                    Some(read_static_authority_revision(db, tenant_id, user.id).await?);
                let granted_permissions =
                    RbacService::get_user_permissions_authoritative(db, &tenant_id, &user.id)
                        .await
                        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?;

                // Dormant grants — permissions owned by modules disabled for
                // this tenant — never enter the request snapshot. Disabling a
                // module therefore revokes its capabilities immediately and
                // everywhere, while the persisted role grants remain intact and
                // reactivate when the module is enabled again. Availability
                // resolution failures fail closed, like role resolution above.
                let (granted_permissions, module_policy_authority) = active_permissions_for_tenant(
                    ctx.runtime_ctx(),
                    tenant_id,
                    user.id,
                    granted_permissions,
                    initialize_policy,
                )
                .await?;

                let effective_permissions = if principal_kind == AuthPrincipalKind::DelegatedUser {
                    restrict_permissions_to_scopes(&granted_permissions, &claims.scopes)
                } else {
                    granted_permissions
                };
                // The JWT role is only a persisted-state hint. Compare it with
                // the raw persisted label for diagnostics, but admit the request
                // using the same module- and scope-filtered permissions that will
                // be placed in the request snapshot.
                let persisted_role =
                    crate::services::auth_lifecycle::AuthLifecycleService::resolve_effective_role(
                        db, tenant_id, user.id,
                    )
                    .await
                    .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?;
                let effective_role = rustok_rbac::resolve_role_hierarchy_with_permissions_on(
                    db,
                    tenant_id,
                    user.id,
                    &effective_permissions,
                )
                .await
                .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?;
                if claims.role != persisted_role {
                    RbacService::record_claim_role_mismatch();
                    warn!(
                        user_id = %user.id,
                        tenant_id = %tenant_id,
                        claimed_role = %claims.role,
                        persisted_role = %persisted_role,
                        effective_role = %effective_role,
                        "rbac_claim_role_mismatch"
                    );
                }

                (
                    user,
                    effective_permissions,
                    effective_role,
                    claims.session_id,
                    SecurityActorKind::User,
                    module_policy_authority,
                )
            }
            AuthPrincipalKind::Service => {
                let client_id = claims.client_id.ok_or((
                    StatusCode::UNAUTHORIZED,
                    "OAuth service token is missing client_id",
                ))?;
                let (
                    permissions,
                    inferred_role,
                    registration_expires_at,
                    registration,
                    module_policy_authority,
                ) = resolve_service_token_permissions(
                    ctx.runtime_ctx(),
                    tenant_id,
                    claims.sub,
                    client_id,
                    &claims.role,
                    &claims.scopes,
                    access_token,
                    claims.jti,
                    initialize_policy,
                )
                .await?;
                durable_credential_expires_at = registration_expires_at;
                oauth_credential = Some(registration);

                (
                    users::Model::default_service_user(claims.sub, tenant_id),
                    permissions,
                    inferred_role,
                    uuid::Uuid::nil(),
                    SecurityActorKind::Service,
                    module_policy_authority,
                )
            }
        };

    // Storage and policy resolution may outlast either credential fence.
    // The signed JWT cannot extend the observed session (including its
    // absolute cap) or durable OAuth registration deadline.
    let verified = rustok_auth::application_clock::admit_now(db)
        .await
        .map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Application database clock unavailable",
            )
        })?;
    let live = auth_config.credential_now().map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Credential authority unavailable",
        )
    })?;
    let decision = rustok_auth::application_clock::decision_time(verified, live).map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Application database clock unavailable",
        )
    })?;
    ensure_access_token_not_expired(
        access_token_expires_at,
        durable_credential_expires_at,
        decision,
    )?;
    // If the deadline was crossed during the clock commit, do not grant
    // access on the older sample. Persist the crossing before classifying
    // it as expiry; an inconclusive observation still denies admission.
    let deadline = access_token_expires_at.min(durable_credential_expires_at);
    if live >= deadline {
        let crossing = rustok_auth::application_clock::admit_now(db)
            .await
            .map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Application database clock unavailable",
                )
            })?;
        if crossing < deadline {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "Application database clock unavailable",
            )
                .into());
        }
        ensure_access_token_not_expired(
            access_token_expires_at,
            durable_credential_expires_at,
            crossing,
        )?;
    }

    // The initial session, account, registration and policy reads preceded
    // asynchronous authority resolution and the independent clock commit.
    // Check the live owner state again; a shortened deadline never extends
    // or silently changes the admitted snapshot.
    let live_module_policy_authority = revalidate_admitted_authority(
        ctx,
        tenant_id,
        &claims,
        access_token,
        &user,
        &permissions,
        &inferred_role,
        principal_kind,
        delegated_credential_issued_at,
        durable_credential_expires_at,
        decision,
        static_authority_revision.as_ref(),
    )
    .await?;

    // Do not bind a different policy observation to an earlier grant read,
    // even when the permissions happen to be equal.
    if live_module_policy_authority != module_policy_authority
        || module_policy_authority
            .as_ref()
            .is_some_and(|policy| !policy.covers(&permissions))
    {
        return Err(authority_changed.into());
    }

    // A healthy replacement keyring need not retain the original key.
    decode_access_token(auth_config, access_token)
        .map_err(|_| (StatusCode::UNAUTHORIZED, "Invalid token signature"))?;
    rustok_auth::application_clock::check_local().map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Application database clock unavailable",
        )
    })?;
    let final_now = auth_config.credential_now().map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "Credential authority unavailable",
        )
    })?;
    if final_now >= deadline {
        let crossing = rustok_auth::application_clock::admit_now(db)
            .await
            .map_err(|_| {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Application database clock unavailable",
                )
            })?;
        if crossing < deadline {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "Application database clock unavailable",
            )
                .into());
        }
        return Err((StatusCode::UNAUTHORIZED, "Access token expired").into());
    }

    // Do not label a pre-invalidation grant read with a fresh epoch.
    // The original token travels with the admitted user into HTTP/WS scopes.
    match crate::services::rbac_runtime::request_authority_epoch(tenant_id, user.id) {
        Some(current) if current == rbac_epoch => {}
        Some(_) => return Err(HttpUserResolutionError::RbacEpochChanged),
        None => return Err(authority_changed.into()),
    }

    Ok(CurrentUser {
        user,
        session_id,
        permissions,
        inferred_role,
        actor_kind,
        principal_kind,
        client_id: claims.client_id,
        scopes: claims.scopes,
        grant_type: claims.grant_type,
        access_token_expires_at: access_token_expires_at.min(durable_credential_expires_at),
        rbac_epoch,
        static_authority_revision: static_authority_revision.map(std::sync::Arc::new),
        oauth_credential,
        module_policy_authority,
    })
}

async fn read_static_authority_revision(
    db: &DatabaseConnection,
    tenant_id: uuid::Uuid,
    user_id: uuid::Uuid,
) -> Result<rustok_rbac::StaticActorAuthorityRevision, (StatusCode, &'static str)> {
    rustok_rbac::read_static_actor_authority_revision_on(db, tenant_id, user_id)
        .await
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Database error"))
}

#[allow(clippy::too_many_arguments)]
async fn revalidate_admitted_authority(
    ctx: &ServerAuthRuntime,
    tenant_id: uuid::Uuid,
    claims: &crate::auth::Claims,
    access_token: &str,
    original_user: &users::Model,
    permissions: &[Permission],
    role: &UserRole,
    principal_kind: AuthPrincipalKind,
    delegated_issued_at: Option<chrono::DateTime<chrono::Utc>>,
    durable_deadline: chrono::DateTime<chrono::Utc>,
    admitted_at: chrono::DateTime<chrono::Utc>,
    static_revision: Option<&rustok_rbac::StaticActorAuthorityRevision>,
) -> Result<Option<std::sync::Arc<RequestModulePolicyAuthority>>, (StatusCode, &'static str)> {
    let db = ctx.runtime_ctx().db();
    let changed = (
        StatusCode::UNAUTHORIZED,
        "Credential authority changed during admission",
    );
    let database_error = (StatusCode::INTERNAL_SERVER_ERROR, "Database error");
    let current_policy = if principal_kind == AuthPrincipalKind::Service {
        let client_id = claims.client_id.ok_or(changed)?;
        let (current_permissions, current_role, current_deadline, _, current_policy) =
            resolve_service_token_permissions(
                ctx.runtime_ctx(),
                tenant_id,
                claims.sub,
                client_id,
                &claims.role,
                &claims.scopes,
                access_token,
                claims.jti,
                false,
            )
            .await?;
        if &current_role != role
            || current_deadline < durable_deadline
            || permissions
                .iter()
                .any(|permission| !current_permissions.contains(permission))
        {
            return Err(changed);
        }
        current_policy
    } else {
        let require_verified = original_user.is_email_verified()
            || ctx.runtime_ctx().settings().features.email_verification;
        match principal_kind {
            AuthPrincipalKind::DirectUser => {
                let session = read_live_direct_session(
                    db,
                    tenant_id,
                    original_user.id,
                    claims.session_id,
                    original_user.recovery_revision,
                    require_verified,
                )
                .await
                .map_err(|_| database_error)?
                .ok_or(changed)?;
                if !session.is_active_at(admitted_at)
                    || session.effective_expires_at() < durable_deadline
                {
                    return Err(changed);
                }
            }
            AuthPrincipalKind::DelegatedUser => {
                let current_user = Users::find_by_id(original_user.id)
                    .filter(users::Column::TenantId.eq(tenant_id))
                    .one(db)
                    .await
                    .map_err(|_| database_error)?
                    .ok_or(changed)?;
                if !current_user.is_active()
                    || current_user.recovery_revision != original_user.recovery_revision
                    || (require_verified && !current_user.is_email_verified())
                {
                    return Err(changed);
                }
                let issued_at = delegated_issued_at.ok_or(changed)?;
                if current_user.rejects_delegated_token_issued_at(issued_at) {
                    return Err(changed);
                }
                let client_id = claims.client_id.ok_or(changed)?;
                let app = resolve_active_oauth_app(
                    db,
                    tenant_id,
                    client_id,
                    AUTHORIZATION_CODE_GRANT_TYPE,
                    &claims.scopes,
                )
                .await?;
                let row = validate_oauth_access_token_registration(
                    db,
                    app.id,
                    tenant_id,
                    AUTHORIZATION_CODE_GRANT_TYPE,
                    claims.jti,
                    access_token,
                    Some(original_user.id),
                    &claims.scopes,
                )
                .await?;
                if row.created_at.with_timezone(&chrono::Utc) != issued_at
                    || row.expires_at.with_timezone(&chrono::Utc) < durable_deadline
                {
                    return Err(changed);
                }
                validate_active_user_consent(
                    db,
                    &app,
                    tenant_id,
                    original_user.id,
                    &claims.scopes,
                    row.consent_granted_at,
                    row.authorization_code_id,
                )
                .await?;
            }
            AuthPrincipalKind::Service => return Err(changed),
        }
        let (active, current_policy) = active_permissions_for_tenant(
            ctx.runtime_ctx(),
            tenant_id,
            original_user.id,
            permissions.to_vec(),
            false,
        )
        .await?;
        if permissions
            .iter()
            .any(|permission| !active.contains(permission))
        {
            return Err(changed);
        }
        let revision = static_revision.ok_or(changed)?;
        if !rustok_rbac::static_actor_authority_covers_on(
            db,
            &tenant_id,
            &original_user.id,
            permissions,
            revision,
        )
        .await
        .map_err(|_| database_error)?
        {
            return Err(changed);
        }
        current_policy
    };
    let tenant = crate::models::tenants::Entity::find_by_id(tenant_id)
        .one(db)
        .await
        .map_err(|_| database_error)?
        .ok_or(changed)?;
    if !tenant.is_active {
        return Err((StatusCode::FORBIDDEN, "Tenant is unavailable"));
    }
    Ok(current_policy)
}

/// Revalidate admitted credential evidence at an asynchronous request
/// boundary without retaining the bearer token or expanding its grants.
/// This is a storage observation, not a transaction/credential-key fence.
/// The caller rechecks the local deadline and latches invalidation on error.
pub(crate) async fn revalidate_request_credential(
    db: &DatabaseConnection,
    tenant_id: uuid::Uuid,
    actor_id: uuid::Uuid,
    credential: &crate::services::rbac_request_scope::RequestCredentialAuthority,
    original_permissions: &[Permission],
    email_verified_at_admission: bool,
) -> Result<(), (StatusCode, &'static str)> {
    let changed = (
        StatusCode::UNAUTHORIZED,
        "Request credential authority changed",
    );
    let database_error = (StatusCode::INTERNAL_SERVER_ERROR, "Database error");
    let local_now = || {
        rustok_auth::application_clock::local_now().map_err(|_| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "Application clock unavailable",
            )
        })
    };
    let now = local_now()?;
    if now >= credential.expires_at || credential.typed().is_none() {
        return Err(changed);
    }

    if credential.principal_kind == AuthPrincipalKind::DirectUser {
        let session = read_live_direct_session(
            db,
            tenant_id,
            actor_id,
            credential.session_id,
            credential.recovery_revision,
            email_verified_at_admission,
        )
        .await
        .map_err(|_| database_error)?
        .ok_or(changed)?;
        let now = local_now()?;
        if now >= credential.expires_at
            || !session.is_active_at(now)
            || session.effective_expires_at() < credential.expires_at
        {
            return Err(changed);
        }
        return Ok(());
    }

    // Client policy, token registration, and delegated consent are one
    // credential observation. No locks or writes span the downstream effect.
    let tx = match db.get_database_backend() {
        DatabaseBackend::Postgres => {
            db.begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
        }
        DatabaseBackend::Sqlite => db.begin().await,
        _ => return Err(database_error),
    }
    .map_err(|_| database_error)?;
    let observed = revalidate_oauth_request_credential(
        &tx,
        tenant_id,
        actor_id,
        credential,
        original_permissions,
        email_verified_at_admission,
        now,
    )
    .await;
    tx.rollback().await.map_err(|_| database_error)?;
    observed?;
    if local_now()? >= credential.expires_at {
        return Err(changed);
    }
    Ok(())
}

async fn revalidate_oauth_request_credential(
    db: &impl ConnectionTrait,
    tenant_id: uuid::Uuid,
    actor_id: uuid::Uuid,
    credential: &crate::services::rbac_request_scope::RequestCredentialAuthority,
    original_permissions: &[Permission],
    email_verified_at_admission: bool,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), (StatusCode, &'static str)> {
    let changed = (
        StatusCode::UNAUTHORIZED,
        "Request credential authority changed",
    );
    let database_error = (StatusCode::INTERNAL_SERVER_ERROR, "Database error");
    if !credential.session_id.is_nil() {
        return Err(changed);
    }
    let tenant = tenants::Entity::find_by_id(tenant_id)
        .one(db)
        .await
        .map_err(|_| database_error)?
        .ok_or(changed)?;
    if !tenant.is_active {
        return Err(changed);
    }

    let user = if credential.principal_kind == AuthPrincipalKind::DelegatedUser {
        let user = Users::find_by_id(actor_id)
            .filter(users::Column::TenantId.eq(tenant_id))
            .one(db)
            .await
            .map_err(|_| database_error)?
            .ok_or(changed)?;
        if !user.is_active()
            || credential.recovery_revision < 0
            || user.recovery_revision != credential.recovery_revision
            || (email_verified_at_admission && !user.is_email_verified())
        {
            return Err(changed);
        }
        Some(user)
    } else {
        None
    };

    let evidence = credential.oauth.as_ref().ok_or(changed)?;
    let (grant_type, subject) = match credential.principal_kind {
        AuthPrincipalKind::DelegatedUser => (AUTHORIZATION_CODE_GRANT_TYPE, Some(actor_id)),
        AuthPrincipalKind::Service => (CLIENT_CREDENTIALS_GRANT_TYPE, None),
        AuthPrincipalKind::DirectUser => return Err(changed),
    };
    let app = resolve_active_oauth_app(
        db,
        tenant_id,
        evidence.client_id,
        grant_type,
        &evidence.scopes,
    )
    .await?;
    if app.id != evidence.app_id || (subject.is_none() && app.id != actor_id) {
        return Err(changed);
    }
    let row = read_live_oauth_registration(
        db,
        app.id,
        tenant_id,
        grant_type,
        evidence.registration_id,
        &evidence.token_hash,
        subject,
        &evidence.scopes,
        now,
    )
    .await?;
    if row.created_at.with_timezone(&chrono::Utc) != evidence.issued_at
        || row.consent_granted_at != evidence.consent_granted_at
        || row.expires_at.with_timezone(&chrono::Utc) < credential.expires_at
    {
        return Err(changed);
    }
    if let Some(user) = user {
        if user.rejects_delegated_token_issued_at(evidence.issued_at) {
            return Err(changed);
        }
        validate_active_user_consent(
            db,
            &app,
            tenant_id,
            actor_id,
            &evidence.scopes,
            row.consent_granted_at,
            row.authorization_code_id,
        )
        .await?;
    } else {
        let grants = app.parsed_granted_permissions().map_err(|_| changed)?;
        let effective = restrict_permissions_to_scopes(&grants, &evidence.scopes);
        if original_permissions
            .iter()
            .any(|permission| !rustok_api::has_effective_permission(&effective, permission))
        {
            return Err(changed);
        }
    }
    Ok(())
}

fn ensure_access_token_not_expired(
    signed_expires_at: chrono::DateTime<chrono::Utc>,
    durable_expires_at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), (StatusCode, &'static str)> {
    if now >= signed_expires_at.min(durable_expires_at) {
        return Err((StatusCode::UNAUTHORIZED, "Access token expired"));
    }
    Ok(())
}

impl<S> FromRequestParts<S> for CurrentUser
where
    S: Send + Sync,
    ServerAuthRuntime: FromRef<S>,
{
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        resolve_current_user(parts, state).await
    }
}

pub struct OptionalCurrentUser(pub Option<CurrentUser>);

impl<S> FromRequestParts<S> for OptionalCurrentUser
where
    S: Send + Sync,
    ServerAuthRuntime: FromRef<S>,
{
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        if !parts
            .headers
            .contains_key(axum::http::header::AUTHORIZATION)
        {
            // Removing a credential after admission is not an anonymous
            // request. A partial admission must also fail closed.
            if matches!(
                parts.extensions.get::<HttpUserAdmission>(),
                Some(HttpUserAdmission::Authenticated { .. })
            ) || parts
                .extensions
                .get::<crate::middleware::auth_context::AdmittedHttpRbacScope>()
                .is_some()
            {
                return Err((StatusCode::UNAUTHORIZED, "Request credentials changed"));
            }
            return Ok(Self(None));
        }

        let current_user = resolve_current_user(parts, state).await?;
        Ok(Self(Some(current_user)))
    }
}

#[cfg(test)]
mod tests;
