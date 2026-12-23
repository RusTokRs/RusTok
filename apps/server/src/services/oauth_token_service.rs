use axum::http::StatusCode;
use chrono::Utc;
use rustok_api::context::{
    oauth_scope_list_is_bounded, parse_oauth_scope_parameter, restrict_permissions_to_scopes,
    scope_matches,
};
use rustok_auth::{AuthRefreshRetryKey, OauthAccessTokenInput, TokenRequest, TokenResponse};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait,
    QueryFilter, QueryOrder, QuerySelect, Set, TransactionTrait, TryIntoModel,
    sea_query::{Expr, LockBehavior, LockType},
};
use uuid::Uuid;

use crate::auth::{self, AuthConfig};
use crate::context::infer_user_role_from_permissions;
use crate::models::{
    oauth_apps, oauth_authorization_codes as oauth_codes,
    oauth_consents::{self, Entity as OAuthConsents},
    oauth_tokens::{self, Entity as OAuthTokens},
    tenants,
    users::{self, Entity as Users},
};
use crate::services::oauth_app::{
    OAuthAppService, lock_oauth_app_for_mutation, registered_redirect_is_allowed,
};
use crate::services::rbac_service::RbacService;
use crate::services::server_runtime_context::ServerAuthRuntime;

pub(super) const CLIENT_CREDENTIALS_GRANT: &str = "client_credentials";
pub(super) const AUTHORIZATION_CODE_GRANT: &str = "authorization_code";
const REFRESH_TOKEN_GRANT: &str = "refresh_token";
const SERVICE_ACCESS_TOKEN_TTL_SECS: u64 = 60 * 60;
const USER_ACCESS_TOKEN_TTL_SECS: u64 = 15 * 60;
const USER_REFRESH_TOKEN_TTL_DAYS: i64 = 30;
/// Absolute cap for one OAuth refresh-token lineage, mirroring the
/// first-party session cap: rotation slides the per-token expiry but
/// never past 90 days from the family's first token.
const USER_REFRESH_FAMILY_ABSOLUTE_LIFETIME_DAYS: i64 = 90;
/// A replay of a rotated-away OAuth refresh token inside this window is
/// rejected without revoking the family because it may be a concurrent
/// duplicate. Proof-bearing requests may recover only the committed live
/// successor. After the window reuse revokes the whole family.
const OAUTH_REFRESH_REUSE_GRACE_SECONDS: i64 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthTokenProtocolError {
    pub status: StatusCode,
    pub error: &'static str,
    pub description: String,
}

impl OAuthTokenProtocolError {
    fn invalid_request(description: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request", description)
    }

    fn invalid_client(description: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "invalid_client", description)
    }

    fn unauthorized_client(description: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "unauthorized_client", description)
    }

    fn invalid_grant(description: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_grant", description)
    }

    fn invalid_scope(description: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_scope", description)
    }

    fn unsupported_grant(description: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            "unsupported_grant_type",
            description,
        )
    }

    fn server_error(description: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            description,
        )
    }

    /// A failed verifier execution is not a negative credential match.
    /// Token exchange and RFC 7009 revocation share this protocol mapping.
    pub(crate) fn client_secret_verification_failed(error: crate::error::Error) -> Self {
        if auth::is_credential_work_unavailable(&error) {
            Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "temporarily_unavailable",
                "Credential processing is temporarily unavailable",
            )
        } else {
            Self::server_error("Client credential verification failed")
        }
    }

    fn new(status: StatusCode, error: &'static str, description: impl Into<String>) -> Self {
        Self {
            status,
            error,
            description: description.into(),
        }
    }
}

type OAuthClock<'a> =
    dyn Fn() -> Result<chrono::DateTime<Utc>, OAuthTokenProtocolError> + Send + Sync + 'a;

async fn verify_application_clock(
    db: &impl ConnectionTrait,
    clock: &OAuthClock<'_>,
) -> Result<chrono::DateTime<Utc>, OAuthTokenProtocolError> {
    let unavailable =
        |_| OAuthTokenProtocolError::server_error("OAuth application database clock unavailable");
    let verified = rustok_auth::application_clock::verified_now(db)
        .await
        .map_err(unavailable)?;
    rustok_auth::application_clock::decision_time(verified, clock()?).map_err(unavailable)
}

fn check_application_clock() -> Result<(), OAuthTokenProtocolError> {
    rustok_auth::application_clock::check_local().map_err(|_| {
        OAuthTokenProtocolError::server_error("OAuth application database clock unavailable")
    })
}

/// Keep all OAuth grant and replay settlement failures on the same
/// protocol boundary; the original database error is never retry advice.
async fn commit_oauth_transaction(
    tx: sea_orm::DatabaseTransaction,
    operation: &'static str,
) -> Result<(), OAuthTokenProtocolError> {
    crate::services::auth_lifecycle::commit_auth_transaction(tx, operation)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("OAuth transaction commit was not confirmed")
        })
}

pub struct OAuthTokenService;

impl OAuthTokenService {
    /// Execute OAuth token issuance at a transport-independent boundary.
    ///
    /// One-shot credentials are consumed in the same database transaction that
    /// persists their replacement. A failed replacement therefore rolls back
    /// consumption instead of destroying an otherwise valid credential family.
    pub async fn exchange(
        runtime: &ServerAuthRuntime,
        tenant_id: Uuid,
        request: &TokenRequest,
        retry_key: Option<&AuthRefreshRetryKey>,
    ) -> Result<TokenResponse, OAuthTokenProtocolError> {
        if retry_key.is_some() && request.grant_type != REFRESH_TOKEN_GRANT {
            return Err(OAuthTokenProtocolError::invalid_request(
                "Refresh retry key is only valid for the refresh_token grant",
            ));
        }
        let auth_config = runtime.auth_config().ok_or_else(|| {
            OAuthTokenProtocolError::server_error("OAuth signing configuration is unavailable")
        })?;
        let clock = || {
            auth_config.credential_now().map_err(|_| {
                OAuthTokenProtocolError::server_error(
                    "OAuth credential clock or signing authority unavailable",
                )
            })
        };
        clock()?;
        let db = runtime.runtime_ctx().db();
        rustok_auth::application_clock::admit_now(db)
            .await
            .map_err(|_| {
                OAuthTokenProtocolError::server_error("Application database clock unavailable")
            })?;
        let require_email_verification =
            runtime.runtime_ctx().settings().features.email_verification;
        let app = resolve_client(db, tenant_id, request).await?;

        let (prepared, scopes, recovery) = match request.grant_type.as_str() {
            CLIENT_CREDENTIALS_GRANT => {
                require_grant(&app, CLIENT_CREDENTIALS_GRANT)?;
                authenticate_client(
                    &app,
                    request.client_secret.as_deref(),
                    OAuthClientOperation::ClientCredentials,
                )
                .await?;
                let tx = db.begin().await.map_err(|_| {
                    OAuthTokenProtocolError::server_error(
                        "Failed to begin client-credentials exchange",
                    )
                })?;
                let current_app = lock_issuance_oauth_app(&tx, app.id, tenant_id).await?;
                ensure_authenticated_client_unchanged(&app, &current_app)?;
                require_grant(&current_app, CLIENT_CREDENTIALS_GRANT)?;
                let scopes = validate_requested_scopes(&current_app, request.scope.as_deref())?;
                verify_application_clock(&tx, &clock).await?;
                let prepared = prepare_service_access_token(&current_app, auth_config, &scopes)?;
                let now = clock()?;
                validate_prepared_deadlines(&prepared, now, None)?;
                let expected_app = record_exchange_usage(&tx, &current_app, now).await?;
                persist_prepared_tokens(&tx, &prepared).await?;
                verify_exchange_app_and_tenant_settlement(&tx, &expected_app).await?;
                let now = verify_application_clock(&tx, &clock).await?;
                validate_prepared_deadlines(&prepared, now, None)?;
                commit_oauth_transaction(tx, "oauth_client_credentials").await?;

                (prepared, scopes, None)
            }
            AUTHORIZATION_CODE_GRANT => {
                require_grant(&app, AUTHORIZATION_CODE_GRANT)?;
                authenticate_client(
                    &app,
                    request.client_secret.as_deref(),
                    OAuthClientOperation::DelegatedExchange,
                )
                .await?;
                let code = required(request.code.as_deref(), "code is required")?;
                let redirect_uri =
                    required(request.redirect_uri.as_deref(), "redirect_uri is required")?;
                let verifier = required(
                    request.code_verifier.as_deref(),
                    "code_verifier is required",
                )?;
                let authorization = validate_authorization_code(
                    db,
                    &app,
                    tenant_id,
                    code,
                    redirect_uri,
                    verifier,
                    &clock,
                )
                .await?;
                let scopes = authorization.scopes_list().map_err(|_| {
                    OAuthTokenProtocolError::invalid_grant("Authorization code scopes are invalid")
                })?;
                let prepared = prepare_user_tokens(
                    db,
                    &app,
                    auth_config,
                    authorization.user_id,
                    &scopes,
                    app.supports_grant_type(REFRESH_TOKEN_GRANT),
                    None,
                    Some(authorization.id),
                    None,
                    &clock,
                )
                .await?;

                commit_authorization_code_exchange(
                    db,
                    &app,
                    &authorization,
                    &prepared,
                    require_email_verification,
                    &clock,
                )
                .await?;
                (prepared, scopes, None)
            }
            REFRESH_TOKEN_GRANT => {
                require_grant(&app, REFRESH_TOKEN_GRANT)?;
                authenticate_client(
                    &app,
                    request.client_secret.as_deref(),
                    OAuthClientOperation::DelegatedExchange,
                )
                .await?;
                let raw_refresh_token = required(
                    request.refresh_token.as_deref(),
                    "refresh_token is required",
                )?;
                let current = validate_refresh_token(
                    db,
                    &app,
                    tenant_id,
                    raw_refresh_token,
                    retry_key.is_some(),
                    &clock,
                )
                .await?;
                let user_id = current.user_id.ok_or_else(|| {
                    OAuthTokenProtocolError::invalid_grant("Refresh token has no associated user")
                })?;
                let family = resolve_refresh_family(db, &current, &clock).await?;
                ensure_refresh_family_live(&family, clock()?)?;
                // OAuth refresh requests may narrow an existing grant, never widen it.
                // An omitted scope retains the original grant; a supplied empty
                // scope must not silently restore the full set of permissions.
                let scopes = scopes_for_refresh(&current.scopes_list(), request.scope.as_deref())?;
                let derived_refresh = retry_key
                    .map(|key| {
                        key.derive_oauth_token(
                            auth_config,
                            tenant_id,
                            app.id,
                            family.family_id,
                            current.id,
                        )
                    })
                    .transpose()
                    .map_err(|_| {
                        OAuthTokenProtocolError::server_error(
                            "Failed to derive OAuth refresh successor",
                        )
                    })?;
                let prepared = prepare_user_tokens(
                    db,
                    &app,
                    auth_config,
                    user_id,
                    &scopes,
                    true,
                    Some(&family),
                    current.authorization_code_id,
                    derived_refresh,
                    &clock,
                )
                .await?;

                let recovery = commit_refresh_rotation(
                    db,
                    &app,
                    &current,
                    &prepared,
                    require_email_verification,
                    retry_key.is_some(),
                    &clock,
                )
                .await?;
                (prepared, scopes, recovery)
            }
            other => {
                return Err(OAuthTokenProtocolError::unsupported_grant(format!(
                    "Grant type `{other}` is not supported"
                )));
            }
        };

        // A confirmed issuance commit does not establish that the credential
        // is still current. Observe a fresh coherent read-only snapshot;
        // never retry, compensate, or classify a publication failure as replay.
        revalidate_oauth_publication(
            db,
            &app,
            &prepared,
            recovery.as_ref(),
            require_email_verification,
            &clock,
        )
        .await?;
        check_application_clock()?;
        prepared.ensure_publishable_signature(auth_config)?;
        let now = clock()?;
        if let Some(window) = recovery {
            window.ensure_live(now)?;
        }
        prepared.into_response(&scopes, now)
    }
}

struct PreparedOAuthTokens {
    access_token: String,
    access_model: oauth_tokens::ActiveModel,
    refresh_token: Option<String>,
    refresh_model: Option<oauth_tokens::ActiveModel>,
    consent_granted_at: Option<sea_orm::prelude::DateTimeWithTimeZone>,
    expires_in: u64,
}

impl PreparedOAuthTokens {
    fn ensure_publishable_signature(
        &self,
        config: &AuthConfig,
    ) -> Result<(), OAuthTokenProtocolError> {
        crate::auth::decode_access_token(config, &self.access_token)
            .map(|_| ())
            .map_err(|_| {
                OAuthTokenProtocolError::server_error(
                    "Prepared OAuth access credential is no longer admissible",
                )
            })
    }

    fn into_response(
        self,
        scopes: &[String],
        now: chrono::DateTime<Utc>,
    ) -> Result<TokenResponse, OAuthTokenProtocolError> {
        validate_prepared_deadlines(&self, now, None)?;
        let expires_in = prepared_access_lifetime(&self.access_model, now, self.expires_in)?;
        Ok(TokenResponse {
            access_token: self.access_token,
            token_type: "Bearer".to_string(),
            expires_in,
            refresh_token: self.refresh_token,
            scope: scopes.join(" "),
        })
    }
}

async fn resolve_client(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    request: &TokenRequest,
) -> Result<oauth_apps::Model, OAuthTokenProtocolError> {
    let client_id = required(request.client_id.as_deref(), "client_id is required")?;
    let client_id = Uuid::parse_str(client_id)
        .map_err(|_| OAuthTokenProtocolError::invalid_client("Invalid client_id format"))?;
    let app =
        oauth_apps::Entity::find_active_security_by_client_id_scoped(db, tenant_id, client_id)
            .await
            .map_err(|_| OAuthTokenProtocolError::server_error("Failed to resolve OAuth client"))?
            .ok_or_else(|| OAuthTokenProtocolError::invalid_client("Unknown or inactive client"))?;

    Ok(app)
}

fn require_grant(
    app: &oauth_apps::Model,
    grant_type: &'static str,
) -> Result<(), OAuthTokenProtocolError> {
    if app.supports_grant_type(grant_type) {
        Ok(())
    } else {
        Err(OAuthTokenProtocolError::unauthorized_client(format!(
            "Client is not allowed to use `{grant_type}`"
        )))
    }
}

#[derive(Clone, Copy)]
enum OAuthClientOperation {
    ClientCredentials,
    DelegatedExchange,
    Revocation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClientAuthentication {
    Public,
    Confidential,
}

/// Only the revocation-specific admission path can construct this proof. The
/// locked mutation must recheck the same app snapshot before using the scope.
pub(crate) struct OAuthRevocationAuthority<'a> {
    app: &'a oauth_apps::Model,
    authentication: ClientAuthentication,
}

impl OAuthRevocationAuthority<'_> {
    pub(crate) fn app(&self) -> &oauth_apps::Model {
        self.app
    }

    pub(crate) fn delegated_only(&self) -> bool {
        self.authentication == ClientAuthentication::Public
    }
}

pub(crate) async fn authenticate_revocation_client<'a>(
    app: &'a oauth_apps::Model,
    client_secret: Option<&str>,
) -> Result<OAuthRevocationAuthority<'a>, OAuthTokenProtocolError> {
    let authentication =
        authenticate_client(app, client_secret, OAuthClientOperation::Revocation).await?;
    Ok(OAuthRevocationAuthority {
        app,
        authentication,
    })
}

fn client_authentication_policy(
    app: &oauth_apps::Model,
    operation: OAuthClientOperation,
    secret_supplied: bool,
) -> Result<ClientAuthentication, OAuthTokenProtocolError> {
    use ClientAuthentication::{Confidential, Public};
    use OAuthClientOperation::{ClientCredentials, DelegatedExchange, Revocation};
    match (app.app_type.as_str(), operation) {
        ("first_party" | "service", ClientCredentials) | ("service", Revocation) => {
            Ok(Confidential)
        }
        // The same first-party registration serves a public browser and a
        // confidential SSR backend. An explicit revocation secret is verified,
        // never silently downgraded to the browser's delegated-only scope.
        ("first_party", Revocation) if secret_supplied => Ok(Confidential),
        ("first_party" | "mobile", DelegatedExchange | Revocation) => Ok(Public),
        // Existing third-party PKCE registrations without a stored secret
        // retain their public-client policy; they cannot obtain service grants.
        ("third_party", DelegatedExchange | Revocation) => {
            if app.client_secret_hash.is_some() {
                Ok(Confidential)
            } else {
                Ok(Public)
            }
        }
        _ => Err(OAuthTokenProtocolError::invalid_client(
            "Client type does not support this OAuth operation",
        )),
    }
}

async fn authenticate_client(
    app: &oauth_apps::Model,
    client_secret: Option<&str>,
    operation: OAuthClientOperation,
) -> Result<ClientAuthentication, OAuthTokenProtocolError> {
    if client_secret.is_some_and(|secret| secret.len() > rustok_auth::MAX_PASSWORD_LENGTH_BYTES) {
        return Err(OAuthTokenProtocolError::invalid_client(
            "Invalid client credentials",
        ));
    }
    let authentication = client_authentication_policy(app, operation, client_secret.is_some())?;
    if authentication == ClientAuthentication::Public {
        return Ok(authentication);
    }
    let secret_hash = app.client_secret_hash.as_deref().ok_or_else(|| {
        OAuthTokenProtocolError::invalid_client("Confidential client credentials are required")
    })?;
    let secret = client_secret
        .filter(|value| !value.is_empty())
        .ok_or_else(|| OAuthTokenProtocolError::invalid_client("client_secret is required"))?;
    let valid =
        OAuthAppService::verify_client_secret_async(secret.to_string(), secret_hash.to_string())
            .await
            .map_err(OAuthTokenProtocolError::client_secret_verification_failed)?;

    if valid {
        Ok(authentication)
    } else {
        Err(OAuthTokenProtocolError::invalid_client(
            "Invalid client credentials",
        ))
    }
}

fn parse_requested_scopes(value: &str) -> Result<Vec<String>, OAuthTokenProtocolError> {
    parse_oauth_scope_parameter(value).ok_or_else(|| {
        OAuthTokenProtocolError::invalid_scope(
            "scope must contain tokens separated by a single ASCII space",
        )
    })
}

fn validate_requested_scopes(
    app: &oauth_apps::Model,
    requested: Option<&str>,
) -> Result<Vec<String>, OAuthTokenProtocolError> {
    let allowed = app.scopes_list();
    let requested = match requested {
        Some(requested) => parse_requested_scopes(requested)?,
        None => allowed.clone(),
    };
    if requested.is_empty() {
        return Err(OAuthTokenProtocolError::invalid_scope(
            "Requested scope must not be empty",
        ));
    }
    validate_scope_subset(&allowed, &requested)?;
    Ok(requested)
}

fn scopes_for_refresh(
    current: &[String],
    requested: Option<&str>,
) -> Result<Vec<String>, OAuthTokenProtocolError> {
    let narrowed = match requested {
        Some(requested) => parse_requested_scopes(requested)?,
        None => current.to_vec(),
    };
    if narrowed.is_empty() {
        return Err(OAuthTokenProtocolError::invalid_scope(
            "Refresh scope must not be empty",
        ));
    }
    validate_scope_subset(current, &narrowed)?;
    Ok(narrowed)
}

fn validate_scope_subset(
    allowed: &[String],
    requested: &[String],
) -> Result<(), OAuthTokenProtocolError> {
    // An empty persisted authorization code or refresh grant must not pass
    // a vacuous subset check and be exchanged for a new credential.
    if !requested.is_empty()
        && oauth_scope_list_is_bounded(allowed)
        && oauth_scope_list_is_bounded(requested)
        && requested.iter().all(|scope| scope_matches(allowed, scope))
    {
        Ok(())
    } else {
        Err(OAuthTokenProtocolError::invalid_scope(
            "One or more requested scopes are not allowed",
        ))
    }
}

async fn validate_authorization_code(
    db: &DatabaseConnection,
    app: &oauth_apps::Model,
    tenant_id: Uuid,
    raw_code: &str,
    redirect_uri: &str,
    verifier: &str,
    clock: &OAuthClock<'_>,
) -> Result<oauth_codes::Model, OAuthTokenProtocolError> {
    let code_hash = rustok_auth::hash_presented_oauth_authorization_code(raw_code)
        .ok_or_else(|| OAuthTokenProtocolError::invalid_grant("Invalid authorization code"))?;
    let code = oauth_codes::Entity::find()
        .filter(oauth_codes::Column::CodeHash.eq(code_hash))
        .filter(oauth_codes::Column::AppId.eq(app.id))
        .filter(oauth_codes::Column::TenantId.eq(tenant_id))
        .one(db)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to validate authorization code")
        })?
        .ok_or_else(|| {
            OAuthTokenProtocolError::invalid_grant(
                "Authorization code is invalid, expired, or already used",
            )
        })?;

    if code.app_id != app.id || code.tenant_id != tenant_id {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Authorization code is not bound to this client and tenant",
        ));
    }
    if code.redirect_uri != redirect_uri {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "redirect_uri does not match the authorization request",
        ));
    }
    if !registered_redirect_is_allowed(app, &code.redirect_uri) {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Authorization code redirect URI is no longer registered",
        ));
    }
    if code.code_challenge_method != "S256" {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Unsupported PKCE challenge method",
        ));
    }

    if !rustok_auth::verify_pkce_s256(&code.code_challenge, verifier) {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "PKCE verification failed",
        ));
    }
    if code.used_at.is_some() {
        revoke_authorization_code_family(db, app, &code, clock).await?;
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Authorization code is invalid, expired, or already used",
        ));
    }
    let now = verify_application_clock(db, clock).await?;
    if !code.is_active_at(now) {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Authorization code is invalid, expired, or already used",
        ));
    }

    let scopes = code.scopes_list().map_err(|_| {
        OAuthTokenProtocolError::invalid_grant("Authorization code scopes are invalid")
    })?;
    validate_scope_subset(&app.scopes_list(), &scopes)?;
    let (user, consent_granted_at, consent_id) =
        validate_active_subject_and_consent(db, app, tenant_id, code.user_id, &scopes).await?;
    validate_code_consent_epoch(&code, consent_granted_at.as_ref(), consent_id)?;
    if user.rejects_delegated_token_issued_at(code.created_at.with_timezone(&Utc)) {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Authorization code predates the current credential state",
        ));
    }
    Ok(code)
}

// Consent UUID is the generation authority; time is an additional bound,
// never evidence that an unbound legacy code belongs to the current grant.
fn validate_code_consent_epoch(
    code: &oauth_codes::Model,
    consent_granted_at: Option<&sea_orm::prelude::DateTimeWithTimeZone>,
    consent_id: Option<Uuid>,
) -> Result<(), OAuthTokenProtocolError> {
    if code.consent_id != consent_id
        || consent_granted_at.is_some() != consent_id.is_some()
        || consent_granted_at.is_some_and(|granted_at| &code.created_at < granted_at)
    {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Authorization code predates the current consent epoch",
        ));
    }
    Ok(())
}

async fn validate_refresh_token(
    db: &DatabaseConnection,
    app: &oauth_apps::Model,
    tenant_id: Uuid,
    raw_token: &str,
    allow_recovery: bool,
    clock: &OAuthClock<'_>,
) -> Result<oauth_tokens::Model, OAuthTokenProtocolError> {
    let token_hash = rustok_auth::hash_presented_refresh_token(raw_token)
        .ok_or_else(|| OAuthTokenProtocolError::invalid_grant("Invalid refresh token"))?;
    let token = OAuthTokens::find()
        .filter(oauth_tokens::Column::TokenHash.eq(token_hash.clone()))
        .filter(oauth_tokens::Column::AppId.eq(app.id))
        .filter(oauth_tokens::Column::TenantId.eq(tenant_id))
        .filter(oauth_tokens::Column::GrantType.eq(AUTHORIZATION_CODE_GRANT))
        .filter(oauth_tokens::Column::TokenKind.eq(oauth_tokens::TOKEN_KIND_REFRESH))
        .one(db)
        .await
        .map_err(|_| OAuthTokenProtocolError::server_error("Failed to validate refresh token"))?;
    let now = verify_application_clock(db, clock).await?;
    let token = match token {
        Some(token)
            if (token.revoked_at.is_none()
                && token.created_at.with_timezone(&Utc) <= now
                && token.expires_at.with_timezone(&Utc) > now)
                || (allow_recovery && within_refresh_rotation_grace(&token, now)) =>
        {
            token
        }
        _ => {
            // No admissible live or recoverable token holds this hash. If it is a rotated-away
            // token replayed after the grace window, that is theft
            // evidence: revoke the whole family before failing closed
            // (RFC 9700 refresh-token reuse guidance).
            detect_oauth_refresh_reuse(db, app, tenant_id, &token_hash, clock).await?;
            return Err(OAuthTokenProtocolError::invalid_grant(
                "Refresh token is invalid, expired, or already used",
            ));
        }
    };
    let user_id = token.user_id.ok_or_else(|| {
        OAuthTokenProtocolError::invalid_grant("Refresh token has no associated user")
    })?;
    let scopes = token.scopes_list();
    validate_scope_subset(&app.scopes_list(), &scopes)?;
    let (user, consent_granted_at, consent_id) =
        validate_active_subject_and_consent(db, app, tenant_id, user_id, &scopes).await?;
    if user.rejects_delegated_token_issued_at(token.created_at.with_timezone(&Utc)) {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Refresh token predates the current credential state",
        ));
    }
    if token.consent_granted_at != consent_granted_at {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Refresh token predates the current consent epoch",
        ));
    }
    validate_token_consent_generation(db, &token, consent_id).await?;
    Ok(token)
}

// The family already preserves its immutable authorization_code_id.
// Resolve that evidence instead of copying a second generation to descendants.
async fn validate_token_consent_generation<C: ConnectionTrait>(
    db: &C,
    token: &oauth_tokens::Model,
    consent_id: Option<Uuid>,
) -> Result<(), OAuthTokenProtocolError> {
    let Some(consent_id) = consent_id else {
        return Ok(());
    };
    let user_id = token.user_id.ok_or_else(|| {
        OAuthTokenProtocolError::invalid_grant("Refresh token has no associated user")
    })?;
    if !OAuthConsents::matches_consumed_code_generation(
        db,
        token.authorization_code_id,
        consent_id,
        token.app_id,
        user_id,
        token.tenant_id,
    )
    .await
    .map_err(|_| OAuthTokenProtocolError::server_error("Failed to validate consent generation"))?
    {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Refresh token belongs to a different or unbound consent generation",
        ));
    }
    Ok(())
}

#[derive(Debug)]
struct RefreshTokenFamily {
    family_id: Uuid,
    created_at: chrono::DateTime<Utc>,
}

fn refresh_family_deadline(
    created_at: chrono::DateTime<Utc>,
) -> Result<chrono::DateTime<Utc>, OAuthTokenProtocolError> {
    created_at
        .checked_add_signed(chrono::Duration::days(
            USER_REFRESH_FAMILY_ABSOLUTE_LIFETIME_DAYS,
        ))
        .ok_or_else(|| {
            OAuthTokenProtocolError::invalid_grant(
                "Refresh token family has an invalid creation timestamp",
            )
        })
}

fn ensure_refresh_family_live(
    family: &RefreshTokenFamily,
    now: chrono::DateTime<Utc>,
) -> Result<(), OAuthTokenProtocolError> {
    if family.created_at > now {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Refresh token family has a future creation timestamp",
        ));
    }
    if now >= refresh_family_deadline(family.created_at)? {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Refresh token family exceeded its maximum lifetime",
        ));
    }
    Ok(())
}

/// Floor the response lifetime to complete seconds, rejecting credentials
/// whose remaining lifetime is too short to advertise a positive TTL.
fn remaining_access_lifetime(
    expires_at: chrono::DateTime<Utc>,
    now: chrono::DateTime<Utc>,
    maximum: u64,
) -> Result<u64, OAuthTokenProtocolError> {
    let seconds = expires_at.signed_duration_since(now).num_seconds();
    if seconds <= 0 {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "OAuth access credential has no remaining lifetime",
        ));
    }
    Ok((seconds as u64).min(maximum))
}

fn prepared_token_expiry(
    model: &oauth_tokens::ActiveModel,
) -> Result<chrono::DateTime<Utc>, OAuthTokenProtocolError> {
    match &model.expires_at {
        sea_orm::ActiveValue::Set(value) => Ok(value.with_timezone(&Utc)),
        _ => Err(OAuthTokenProtocolError::server_error(
            "Missing prepared OAuth token expiry",
        )),
    }
}

fn prepared_token_creation(
    model: &oauth_tokens::ActiveModel,
) -> Result<chrono::DateTime<Utc>, OAuthTokenProtocolError> {
    match &model.created_at {
        sea_orm::ActiveValue::Set(value) => Ok(value.with_timezone(&Utc)),
        _ => Err(OAuthTokenProtocolError::server_error(
            "Missing prepared OAuth token creation time",
        )),
    }
}

fn prepared_access_lifetime(
    model: &oauth_tokens::ActiveModel,
    now: chrono::DateTime<Utc>,
    maximum: u64,
) -> Result<u64, OAuthTokenProtocolError> {
    if now < prepared_token_creation(model)? {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "OAuth credential creation time is in the future",
        ));
    }
    remaining_access_lifetime(prepared_token_expiry(model)?, now, maximum)
}

// Validate the actual persistence models, not merely the preparation DTO.
// A root inserted with a different code would otherwise publish a different
// generation even though the presented credential passed the live fence.
fn validate_prepared_consent_lineage(
    prepared: &PreparedOAuthTokens,
    expected_code_id: Option<Uuid>,
) -> Result<(), OAuthTokenProtocolError> {
    for model in std::iter::once(&prepared.access_model).chain(prepared.refresh_model.iter()) {
        if !matches!(&model.authorization_code_id, Set(id) if *id == expected_code_id)
            || !matches!(&model.consent_granted_at, Set(epoch) if epoch == &prepared.consent_granted_at)
        {
            return Err(OAuthTokenProtocolError::invalid_grant(
                "Prepared OAuth credential consent lineage changed",
            ));
        }
    }
    Ok(())
}

fn validate_prepared_deadlines(
    prepared: &PreparedOAuthTokens,
    now: chrono::DateTime<Utc>,
    family_deadline: Option<chrono::DateTime<Utc>>,
) -> Result<(), OAuthTokenProtocolError> {
    prepared_access_lifetime(&prepared.access_model, now, prepared.expires_in)?;
    for model in std::iter::once(&prepared.access_model).chain(prepared.refresh_model.iter()) {
        let expiry = prepared_token_expiry(model)?;
        if prepared_token_creation(model)? > now
            || expiry <= now
            || family_deadline.is_some_and(|deadline| expiry > deadline)
        {
            return Err(OAuthTokenProtocolError::invalid_grant(
                "Prepared OAuth credential exceeds its current lifetime boundary",
            ));
        }
    }
    Ok(())
}

/// Only a committed rotation records matching consumption and revocation
/// timestamps. An explicit revoke, future timestamp or corrupt history
/// is not evidence of a benign concurrent rotation.
fn committed_refresh_rotation_at(token: &oauth_tokens::Model) -> Option<chrono::DateTime<Utc>> {
    let revoked_at = token.revoked_at.as_ref()?;
    if token.last_used_at.as_ref() != Some(revoked_at)
        || revoked_at < &token.created_at
        || revoked_at >= &token.expires_at
    {
        return None;
    }
    Some(revoked_at.with_timezone(&Utc))
}

fn within_refresh_rotation_grace(stale: &oauth_tokens::Model, now: chrono::DateTime<Utc>) -> bool {
    let Some(rotated_at) = committed_refresh_rotation_at(stale) else {
        return false;
    };
    let age = now.signed_duration_since(rotated_at);
    age >= chrono::Duration::zero()
        && age < chrono::Duration::seconds(OAUTH_REFRESH_REUSE_GRACE_SECONDS)
}

/// Resolve the canonical lineage of the presented refresh token.
/// A referenced root that is missing or belongs to another
/// client/tenant/subject fails closed. A referenced row must itself be a
/// root of the same authorization-code lineage and cannot postdate the
/// descendant: accepting a different or newer root could reset the cap.
async fn resolve_refresh_family<C>(
    db: &C,
    current: &oauth_tokens::Model,
    clock: &OAuthClock<'_>,
) -> Result<RefreshTokenFamily, OAuthTokenProtocolError>
where
    C: ConnectionTrait,
{
    let now = verify_application_clock(db, clock).await?;
    let family_id = current.family_id;
    if family_id.is_nil()
        || current.id.is_nil()
        || current.user_id.is_none_or(|id| id.is_nil())
        || current.created_at.with_timezone(&Utc) > now
    {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Refresh token family identity or creation time is invalid",
        ));
    }
    let created_at = if family_id == current.id {
        current.created_at.with_timezone(&Utc)
    } else {
        let root = OAuthTokens::find_by_id(family_id)
            .filter(oauth_tokens::Column::AppId.eq(current.app_id))
            .filter(oauth_tokens::Column::TenantId.eq(current.tenant_id))
            .filter(oauth_tokens::Column::UserId.eq(current.user_id))
            .filter(oauth_tokens::Column::GrantType.eq(AUTHORIZATION_CODE_GRANT))
            .filter(oauth_tokens::Column::TokenKind.eq(oauth_tokens::TOKEN_KIND_REFRESH))
            .one(db)
            .await
            .map_err(|_| {
                OAuthTokenProtocolError::server_error("Failed to resolve refresh token family")
            })?
            .ok_or_else(|| {
                OAuthTokenProtocolError::invalid_grant("Refresh token family root is unavailable")
            })?;
        let now = verify_application_clock(db, clock).await?;
        if root.family_id != root.id
            || root.authorization_code_id != current.authorization_code_id
            || root.consent_granted_at != current.consent_granted_at
            || root.created_at > current.created_at
            || committed_refresh_rotation_at(&root).is_none_or(|at| at > now)
        {
            return Err(OAuthTokenProtocolError::invalid_grant(
                "Refresh token family root is inconsistent",
            ));
        }
        let invalid_scopes = || {
            OAuthTokenProtocolError::invalid_grant("Refresh token family scopes are inconsistent")
        };
        let root_scopes = root.decoded_scopes().map_err(|_| invalid_scopes())?;
        let current_scopes = current.decoded_scopes().map_err(|_| invalid_scopes())?;
        validate_scope_subset(&root_scopes, &current_scopes).map_err(|_| invalid_scopes())?;
        root.created_at.with_timezone(&Utc)
    };

    Ok(RefreshTokenFamily {
        family_id,
        created_at,
    })
}

/// Rotation is serialized by the app/subject mutation fences. Match the
/// database's family-wide uniqueness rule, including expired but unrevoked
/// rows. A live predecessor/successor must be the exact sole family head;
/// a revoked predecessor may have no head (or one matching its lineage).
async fn ensure_single_unrevoked_refresh<C>(
    db: &C,
    current: &oauth_tokens::Model,
    family_id: Uuid,
) -> Result<(), OAuthTokenProtocolError>
where
    C: ConnectionTrait,
{
    let heads = OAuthTokens::find()
        .filter(oauth_tokens::Column::FamilyId.eq(family_id))
        .filter(oauth_tokens::Column::TokenKind.eq(oauth_tokens::TOKEN_KIND_REFRESH))
        .filter(oauth_tokens::Column::RevokedAt.is_null())
        .limit(2)
        .all(db)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to validate OAuth refresh lineage")
        })?;
    if heads.len() > 1 {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Refresh token family has multiple unrevoked branches",
        ));
    }
    let head = heads.first();
    if head.is_some_and(|head| {
        head.app_id != current.app_id
            || head.tenant_id != current.tenant_id
            || head.user_id != current.user_id
            || head.grant_type != AUTHORIZATION_CODE_GRANT
            || head.authorization_code_id != current.authorization_code_id
            || head.consent_granted_at != current.consent_granted_at
    }) || (current.revoked_at.is_none() && head != Some(current))
    {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Refresh token family head changed or is inconsistent",
        ));
    }
    Ok(())
}

/// Detect a replayed revoked OAuth refresh token and durably revoke the
/// entire active family. A DB failure must propagate so callers can retry.
/// Invalid/unknown tokens without a revoked record remain invalid_grant.
async fn detect_oauth_refresh_reuse(
    db: &DatabaseConnection,
    authenticated_app: &oauth_apps::Model,
    tenant_id: Uuid,
    token_hash: &str,
    clock: &OAuthClock<'_>,
) -> Result<bool, OAuthTokenProtocolError> {
    let app_id = authenticated_app.id;
    // Reject unknown tokens without taking an app mutation lock. A recognized
    // revoked token needs a second authoritative read after that lock; the
    // preflight record itself must never drive a security-sensitive update.
    let candidate = OAuthTokens::find()
        .filter(oauth_tokens::Column::TokenHash.eq(token_hash))
        .filter(oauth_tokens::Column::AppId.eq(app_id))
        .filter(oauth_tokens::Column::TenantId.eq(tenant_id))
        .filter(oauth_tokens::Column::GrantType.eq(AUTHORIZATION_CODE_GRANT))
        .filter(oauth_tokens::Column::TokenKind.eq(oauth_tokens::TOKEN_KIND_REFRESH))
        .filter(oauth_tokens::Column::RevokedAt.is_not_null())
        .one(db)
        .await
        .map_err(|error| {
            tracing::error!(%error, %app_id, %tenant_id, "Failed to check OAuth refresh token reuse");
            OAuthTokenProtocolError::server_error("Failed to check refresh-token reuse")
        })?;
    let Some(candidate) = candidate else {
        return Ok(false);
    };

    // Token issuance and refresh rotation both acquire the app row first.
    // Hold that same fence across the decisive replay read and family revoke,
    // so a concurrent exchange cannot mint a live successor after this update.
    // Replay revocation is itself an authenticated client mutation. An app
    // that rotated its secret or lost authority during preflight cannot
    // authorize this security effect with the stale client snapshot.
    let tx = db.begin().await.map_err(|error| {
        tracing::error!(%error, %app_id, %tenant_id, "Failed to start OAuth refresh reuse transaction");
        OAuthTokenProtocolError::server_error("Failed to begin refresh-token reuse revocation")
    })?;
    let locked_app = lock_active_oauth_app(&tx, app_id, tenant_id).await?;
    ensure_authenticated_client_unchanged(authenticated_app, &locked_app)?;
    require_grant(&locked_app, REFRESH_TOKEN_GRANT)?;
    let stale = OAuthTokens::find_by_id(candidate.id)
        .filter(oauth_tokens::Column::TokenHash.eq(token_hash))
        .filter(oauth_tokens::Column::AppId.eq(app_id))
        .filter(oauth_tokens::Column::TenantId.eq(tenant_id))
        .filter(oauth_tokens::Column::GrantType.eq(AUTHORIZATION_CODE_GRANT))
        .filter(oauth_tokens::Column::TokenKind.eq(oauth_tokens::TOKEN_KIND_REFRESH))
        .filter(oauth_tokens::Column::RevokedAt.is_not_null())
        .one(&tx)
        .await
        .map_err(|error| {
            tracing::error!(%error, %app_id, %tenant_id, "Failed to recheck OAuth refresh replay under lock");
            OAuthTokenProtocolError::server_error("Failed to recheck refresh-token reuse")
        })?;
    let Some(stale) = stale else {
        tx.rollback().await.map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to finish refresh-token reuse check")
        })?;
        return Ok(false);
    };
    let now = verify_application_clock(&tx, clock).await?;
    // A rotation recorded in the future is not elapsed-grace evidence.
    // Do not destroy a lineage because another replica's clock is ahead.
    if committed_refresh_rotation_at(&stale).is_some_and(|at| at > now) {
        return Err(OAuthTokenProtocolError::server_error(
            "OAuth rotation time is in the future",
        ));
    }
    if within_refresh_rotation_grace(&stale, now) {
        // Do not keep the SQLite writer reserved until a detached Drop rollback
        // completes; release it before the caller returns invalid_grant.
        tx.rollback().await.map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to finish refresh-token reuse check")
        })?;
        return Ok(false);
    }

    let family_id = stale.family_id;
    let user_id = stale.user_id.ok_or_else(|| {
        OAuthTokenProtocolError::server_error("Replayed OAuth refresh token has no subject")
    })?;
    tracing::warn!(
        app_id = %app_id,
        user_id = ?stale.user_id,
        family_id = %family_id,
        "OAuth refresh token reuse detected; revoking token family"
    );

    let result = revoke_oauth_token_scope_in_tx(
        &tx,
        sea_orm::Condition::all()
            .add(oauth_tokens::Column::AppId.eq(app_id))
            .add(oauth_tokens::Column::TenantId.eq(tenant_id))
            .add(oauth_tokens::Column::UserId.eq(user_id))
            .add(oauth_tokens::Column::FamilyId.eq(family_id)),
        now,
    )
    .await;
    if let Err(error) = result {
        tracing::error!(
            %error,
            family_id = %family_id,
            "failed to revoke OAuth refresh token family after reuse detection"
        );
        tx.rollback().await.map_err(|rollback| {
            tracing::error!(%rollback, family_id = %family_id, "Failed to roll back OAuth replay revocation");
            OAuthTokenProtocolError::server_error("Failed to roll back refresh-token reuse revocation")
        })?;
        return Err(OAuthTokenProtocolError::server_error(
            "Failed to revoke replayed refresh-token family",
        ));
    }
    verify_application_clock(&tx, clock).await?;
    commit_oauth_transaction(tx, "oauth_refresh_replay_revocation").await?;
    Ok(true)
}

/// Revoke the delegated token lineage issued from one authorization code.
/// RFC 6749 §4.1.2 requires replay of an authorization code to invalidate the
/// tokens previously issued from that code. The predicate is scoped to the
/// authenticated client, tenant, and subject and covers both registered access
/// rows and refresh rows, so already-issued access JWTs are fenced too.
async fn revoke_authorization_code_family(
    db: &DatabaseConnection,
    authenticated_app: &oauth_apps::Model,
    code: &oauth_codes::Model,
    clock: &OAuthClock<'_>,
) -> Result<bool, OAuthTokenProtocolError> {
    // A replayed authorization code can be observed outside the exchange
    // transaction. Revoke its lineage under the same app-row fence used by
    // code exchange and refresh issuance. This security-only path deliberately
    // does not require an active tenant: a tenant deactivation racing a
    // preflight must not suppress replay invalidation.
    let tx = db.begin().await.map_err(|_| {
        OAuthTokenProtocolError::server_error(
            "Failed to begin authorization-code replay revocation",
        )
    })?;
    let locked_app = lock_active_oauth_app(&tx, code.app_id, code.tenant_id).await?;
    ensure_authenticated_client_unchanged(authenticated_app, &locked_app)?;
    require_grant(&locked_app, AUTHORIZATION_CODE_GRANT)?;

    // The preflight code is only a locator. Re-read its terminal state after
    // the app fence so a concurrent exchange that won while this request was
    // waiting is also recognized, while an unused code is never revoked.
    let stored = oauth_codes::Entity::find_by_id(code.id)
        .filter(oauth_codes::Column::AppId.eq(code.app_id))
        .filter(oauth_codes::Column::TenantId.eq(code.tenant_id))
        .one(&tx)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error(
                "Failed to recheck authorization-code replay under lock",
            )
        })?;
    let Some(stored) = stored else {
        tx.rollback().await.map_err(|_| {
            OAuthTokenProtocolError::server_error(
                "Failed to finish authorization-code replay check",
            )
        })?;
        return Ok(false);
    };
    if stored.code_hash != code.code_hash
        || stored.user_id != code.user_id
        || stored.used_at.is_none()
    {
        tx.rollback().await.map_err(|_| {
            OAuthTokenProtocolError::server_error(
                "Failed to finish authorization-code replay check",
            )
        })?;
        return Ok(false);
    }

    if let Err(error) = revoke_authorization_code_family_in_tx(&tx, &stored, clock).await {
        tx.rollback().await.map_err(|_| {
            OAuthTokenProtocolError::server_error(
                "Failed to roll back authorization-code replay revocation",
            )
        })?;
        return Err(error);
    }
    commit_oauth_transaction(tx, "oauth_code_replay_revocation").await?;
    Ok(true)
}

async fn revoke_authorization_code_family_in_tx(
    db: &sea_orm::DatabaseTransaction,
    code: &oauth_codes::Model,
    clock: &OAuthClock<'_>,
) -> Result<(), OAuthTokenProtocolError> {
    // Like refresh replay, use corroborated credential time inside the
    // app fence. A fault before settlement must abort the security mutation.
    let now = verify_application_clock(db, clock).await?;
    let revoked = revoke_oauth_token_scope_in_tx(
        db,
        sea_orm::Condition::all()
            .add(oauth_tokens::Column::AuthorizationCodeId.eq(code.id))
            .add(oauth_tokens::Column::AppId.eq(code.app_id))
            .add(oauth_tokens::Column::TenantId.eq(code.tenant_id))
            .add(oauth_tokens::Column::UserId.eq(code.user_id))
            .add(oauth_tokens::Column::GrantType.eq(AUTHORIZATION_CODE_GRANT)),
        now,
    )
    .await
    .map_err(|_| {
        OAuthTokenProtocolError::server_error("Failed to revoke replayed authorization code")
    })?;
    verify_application_clock(db, clock).await?;
    tracing::warn!(
        app_id = %code.app_id,
        tenant_id = %code.tenant_id,
        user_id = %code.user_id,
        authorization_code_id = %code.id,
        revoked_tokens = revoked,
        "OAuth authorization code replay detected; revoked issued token family"
    );
    Ok(())
}

/// Revoke an exact token scope while holding the canonical app mutation
/// fence. Admit and update the same live rows, then verify the terminal
/// markers of those exact identities. An affected-row count alone cannot
/// establish the effect of a statement with triggers.
pub(crate) async fn revoke_oauth_token_scope_in_tx(
    tx: &sea_orm::DatabaseTransaction,
    scope: sea_orm::Condition,
    now: chrono::DateTime<Utc>,
) -> Result<u64, sea_orm::DbErr> {
    let live = scope.clone().add(oauth_tokens::Column::RevokedAt.is_null());
    let query = OAuthTokens::find()
        .select_only()
        .column(oauth_tokens::Column::Id)
        .filter(live.clone())
        .order_by_asc(oauth_tokens::Column::Id);
    let admitted: Vec<Uuid> = match tx.get_database_backend() {
        DbBackend::Postgres => {
            // A filtered family is not a successful revocation. This setting
            // denies RLS-filtered statements; it does not bypass policies.
            tx.execute_unprepared("SET LOCAL row_security = off")
                .await?;
            tx.execute_unprepared("LOCK TABLE oauth_tokens IN ROW EXCLUSIVE MODE NOWAIT")
                .await?;
            query
                .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
                .into_tuple::<Uuid>()
                .all(tx)
                .await?
        }
        DbBackend::Sqlite => {
            // The caller has already reserved the SQLite owner write fence.
            query.into_tuple::<Uuid>().all(tx).await?
        }
        _ => {
            return Err(sea_orm::DbErr::Custom(
                "unsupported OAuth token revocation database".into(),
            ));
        }
    };
    let result = OAuthTokens::update_many()
        .col_expr(oauth_tokens::Column::RevokedAt, Expr::value(now))
        .col_expr(oauth_tokens::Column::UpdatedAt, Expr::value(now))
        .filter(live.clone())
        .exec(tx)
        .await?;
    let inconsistent = || {
        sea_orm::DbErr::Custom("OAuth token revocation did not settle the admitted scope".into())
    };
    if result.rows_affected != admitted.len() as u64 {
        return Err(inconsistent());
    }
    // Read back bounded batches, avoiding an unbounded IN parameter list.
    // Use the same timestamp bindings as the write, including the driver's
    // PostgreSQL timestamp precision. IDs are unique primary keys.
    for batch in admitted.chunks(256) {
        let settled = OAuthTokens::find()
            .select_only()
            .column(oauth_tokens::Column::Id)
            .filter(scope.clone())
            .filter(oauth_tokens::Column::Id.is_in(batch.iter().copied()))
            .filter(oauth_tokens::Column::RevokedAt.eq(now))
            .filter(oauth_tokens::Column::UpdatedAt.eq(now))
            .into_tuple::<Uuid>()
            .all(tx)
            .await?;
        if settled.len() != batch.len() {
            return Err(inconsistent());
        }
    }
    // Also reject an unexpected surviving or newly introduced live row.
    if OAuthTokens::find()
        .select_only()
        .column(oauth_tokens::Column::Id)
        .filter(live)
        .into_tuple::<Uuid>()
        .one(tx)
        .await?
        .is_some()
    {
        return Err(inconsistent());
    }
    Ok(result.rows_affected)
}

// Both credential tables are tenant-scoped independently of member lookup.
const ROLE_MEMBER_SCOPE: &str = "user_id IN (
    SELECT ur.user_id FROM user_roles ur
    JOIN roles r ON r.id = ur.role_id
    JOIN users u ON u.id = ur.user_id AND u.tenant_id = r.tenant_id
    WHERE r.tenant_id = $1 AND r.id = $2
)";

/// A broad revocation may intersect another owner (app-wide versus
/// user-wide). Its caller already holds the corresponding owner mutation
/// fence. Never acquire a new app after a user: prelock exact credential
/// rows in stable order without waiting, or abort the entire transaction.
/// A concrete transaction is mandatory: statement-scoped locks and SET LOCAL
/// on an autocommit connection cannot protect the subsequent mutations.
pub(crate) enum BulkOAuthRevocationScope {
    Application(Uuid),
    User(Uuid),
    RoleMembers(Uuid),
    Consent { app_id: Uuid, user_id: Uuid },
}

pub(crate) async fn lock_bulk_oauth_credentials(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    scope: BulkOAuthRevocationScope,
) -> Result<(), sea_orm::DbErr> {
    match db.get_database_backend() {
        DbBackend::Sqlite => return Ok(()),
        DbBackend::Postgres => {}
        _ => {
            return Err(sea_orm::DbErr::Custom(
                "unsupported OAuth bulk revocation database".into(),
            ));
        }
    }
    // The owner transaction must observe the complete token/code/consent
    // scope, including rows hidden by a SELECT or UPDATE policy. The local
    // setting survives until transaction end and makes filtering an error.
    db.execute_unprepared("SET LOCAL row_security = off")
        .await?;
    let (scope_predicate, values, token_filter, include_consents): (
        &str,
        Vec<sea_orm::Value>,
        &str,
        bool,
    ) = match scope {
        BulkOAuthRevocationScope::Application(id) => {
            ("app_id = $2", vec![tenant_id.into(), id.into()], "", true)
        }
        BulkOAuthRevocationScope::User(id) => (
            "user_id = $2",
            vec![tenant_id.into(), id.into()],
            " AND grant_type = 'authorization_code'",
            false,
        ),
        BulkOAuthRevocationScope::RoleMembers(id) => (
            ROLE_MEMBER_SCOPE,
            vec![tenant_id.into(), id.into()],
            " AND grant_type = 'authorization_code'",
            false,
        ),
        BulkOAuthRevocationScope::Consent { app_id, user_id } => (
            "app_id = $2 AND user_id = $3",
            vec![tenant_id.into(), app_id.into(), user_id.into()],
            "",
            true,
        ),
    };
    // Fixed identifiers only. Retain all candidate locks before the first
    // credential write, including code rows even if no tokens remain.
    for (table, predicate) in [
        ("oauth_tokens", format!("revoked_at IS NULL{token_filter}")),
        ("oauth_authorization_codes", "used_at IS NULL".to_owned()),
        ("oauth_consents", "revoked_at IS NULL".to_owned()),
    ] {
        if table == "oauth_consents" && !include_consents {
            continue;
        }
        // FOR UPDATE NOWAIT only covers tuple locks. Reserve the relation
        // mode needed by the subsequent UPDATE, also without waiting.
        db.execute_unprepared(&format!("LOCK TABLE {table} IN ROW EXCLUSIVE MODE NOWAIT"))
            .await?;
        db.query_all_raw(sea_orm::Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!("SELECT id FROM {table} WHERE tenant_id = $1 AND {scope_predicate} AND {predicate} ORDER BY id FOR UPDATE NOWAIT"),
            values.clone(),
        )).await?;
    }
    Ok(())
}

/// Revoke every live delegated token row for a user inside the caller's
/// credential-change transaction. Registered access rows are revoked here,
/// and the user's `password_changed_at` epoch remains a second fence at
/// validation time.
pub(crate) async fn revoke_user_delegated_tokens_in_tx(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
    now: chrono::DateTime<Utc>,
) -> Result<u64, sea_orm::DbErr> {
    lock_bulk_oauth_credentials(db, tenant_id, BulkOAuthRevocationScope::User(user_id)).await?;
    let revoked = oauth_tokens::Entity::update_many()
        .col_expr(oauth_tokens::Column::RevokedAt, Expr::value(now))
        .col_expr(oauth_tokens::Column::UpdatedAt, Expr::value(now))
        .filter(oauth_tokens::Column::TenantId.eq(tenant_id))
        .filter(oauth_tokens::Column::UserId.eq(user_id))
        .filter(oauth_tokens::Column::GrantType.eq(AUTHORIZATION_CODE_GRANT))
        .filter(oauth_tokens::Column::RevokedAt.is_null())
        .exec(db)
        .await?;
    oauth_codes::Entity::update_many()
        .col_expr(oauth_codes::Column::UsedAt, Expr::value(now))
        .filter(oauth_codes::Column::TenantId.eq(tenant_id))
        .filter(oauth_codes::Column::UserId.eq(user_id))
        .filter(oauth_codes::Column::UsedAt.is_null())
        .exec(db)
        .await?;
    verify_user_delegated_revocation_settlement(db, tenant_id, user_id).await?;
    Ok(revoked.rows_affected)
}

/// Re-observe the previously fenced scope after any later owner writes.
/// No new mutation lock or credential clock dependency is introduced.
pub(super) async fn verify_user_delegated_revocation_settlement(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<(), sea_orm::DbErr> {
    let live_token = oauth_tokens::Entity::find()
        .filter(oauth_tokens::Column::TenantId.eq(tenant_id))
        .filter(oauth_tokens::Column::UserId.eq(user_id))
        .filter(oauth_tokens::Column::GrantType.eq(AUTHORIZATION_CODE_GRANT))
        .filter(oauth_tokens::Column::RevokedAt.is_null())
        .select_only()
        .column(oauth_tokens::Column::Id)
        .into_tuple::<Uuid>()
        .one(db)
        .await?
        .is_some();
    let unused_code = oauth_codes::Entity::find()
        .filter(oauth_codes::Column::TenantId.eq(tenant_id))
        .filter(oauth_codes::Column::UserId.eq(user_id))
        .filter(oauth_codes::Column::UsedAt.is_null())
        .select_only()
        .column(oauth_codes::Column::Id)
        .into_tuple::<Uuid>()
        .one(db)
        .await?
        .is_some();
    if live_token || unused_code {
        return Err(sea_orm::DbErr::Custom(
            "delegated credential revocation left an outstanding credential".into(),
        ));
    }
    Ok(())
}

/// Called with exclusive tenant admission and the destination role lock held
/// by the RBAC control-plane transaction. This tenant fence serializes OAuth
/// code births and exchanges, and membership writers must fence the role.
/// Do not wait on lower credential rows while holding those owner fences.
pub(crate) async fn revoke_role_delegated_credentials_in_tx(
    tx: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    role_id: Uuid,
) -> Result<(), sea_orm::DbErr> {
    lock_bulk_oauth_credentials(
        tx,
        tenant_id,
        BulkOAuthRevocationScope::RoleMembers(role_id),
    )
    .await?;
    let now = rustok_auth::application_clock::verified_now(tx).await?;
    let backend = tx.get_database_backend();
    let statement = |sql: String, values: Vec<sea_orm::Value>| {
        let sql = if backend == DbBackend::Sqlite {
            sql.replace('$', "?")
        } else {
            sql
        };
        sea_orm::Statement::from_sql_and_values(backend, sql, values)
    };
    let token_scope = format!(
        "tenant_id = $1 AND {ROLE_MEMBER_SCOPE} AND grant_type = 'authorization_code' AND revoked_at IS NULL"
    );
    let code_scope = format!("tenant_id = $1 AND {ROLE_MEMBER_SCOPE} AND used_at IS NULL");
    let values: [sea_orm::Value; 3] = [tenant_id.into(), role_id.into(), now.into()];
    tx.execute_raw(statement(
        format!("UPDATE oauth_tokens SET revoked_at = $3, updated_at = $3 WHERE {token_scope}"),
        values.to_vec(),
    ))
    .await?;
    tx.execute_raw(statement(
        format!("UPDATE oauth_authorization_codes SET used_at = $3 WHERE {code_scope}"),
        values.to_vec(),
    ))
    .await?;

    if tx
        .query_one_raw(statement(
            format!(
                "SELECT 1 FROM oauth_tokens WHERE {token_scope}
                 UNION ALL SELECT 1 FROM oauth_authorization_codes WHERE {code_scope} LIMIT 1"
            ),
            vec![tenant_id.into(), role_id.into()],
        ))
        .await?
        .is_some()
    {
        return Err(sea_orm::DbErr::Custom(
            "role grant replacement left outstanding delegated credentials".into(),
        ));
    }
    Ok(())
}

async fn validate_active_subject_and_consent(
    db: &DatabaseConnection,
    app: &oauth_apps::Model,
    tenant_id: Uuid,
    user_id: Uuid,
    scopes: &[String],
) -> Result<
    (
        users::Model,
        Option<sea_orm::prelude::DateTimeWithTimeZone>,
        Option<Uuid>,
    ),
    OAuthTokenProtocolError,
> {
    let user = Users::find_by_id(user_id)
        .filter(users::Column::TenantId.eq(tenant_id))
        .one(db)
        .await
        .map_err(|_| OAuthTokenProtocolError::server_error("Failed to validate OAuth subject"))?
        .filter(|user| user.is_active())
        .ok_or_else(|| {
            OAuthTokenProtocolError::invalid_grant("OAuth subject is missing or inactive")
        })?;

    let mut consent_granted_at = None;
    let mut consent_id = None;
    if app.requires_user_consent() {
        let consent = OAuthConsents::find_active_consent(db, app.id, user.id, tenant_id)
            .await
            .map_err(|_| OAuthTokenProtocolError::server_error("Failed to validate OAuth consent"))?
            .ok_or_else(|| {
                OAuthTokenProtocolError::invalid_grant("OAuth consent is missing or revoked")
            })?;
        let consent_scopes = consent.scopes_list().map_err(|_| {
            OAuthTokenProtocolError::invalid_grant("Stored OAuth consent scopes are invalid")
        })?;
        validate_scope_subset(&consent_scopes, scopes)?;
        consent_granted_at = Some(consent.granted_at);
        consent_id = Some(consent.id);
    }

    Ok((user, consent_granted_at, consent_id))
}

async fn validate_locked_oauth_consent<C>(
    db: &C,
    app: &oauth_apps::Model,
    tenant_id: Uuid,
    user_id: Uuid,
    scopes: &[String],
    expected_granted_at: Option<sea_orm::prelude::DateTimeWithTimeZone>,
) -> Result<Option<oauth_consents::Model>, OAuthTokenProtocolError>
where
    C: ConnectionTrait,
{
    if !app.requires_user_consent() {
        return Ok(None);
    }

    let consent = OAuthConsents::find_active_consent(db, app.id, user_id, tenant_id)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error(
                "Failed to revalidate OAuth consent during token issuance",
            )
        })?
        .ok_or_else(|| {
            OAuthTokenProtocolError::invalid_grant(
                "OAuth consent was revoked during token issuance",
            )
        })?;

    let consent_scopes = consent.scopes_list().map_err(|_| {
        OAuthTokenProtocolError::invalid_grant("Stored OAuth consent scopes are invalid")
    })?;
    validate_scope_subset(&consent_scopes, scopes)?;
    if expected_granted_at.as_ref() != Some(&consent.granted_at) {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "OAuth consent changed during token issuance",
        ));
    }

    Ok(Some(consent))
}

struct ExchangeSubject {
    user: users::Model,
    consent: Option<oauth_consents::Model>,
}

impl ExchangeSubject {
    /// The locks exclude concurrent owner writes, not side effects of our
    /// own token inserts. Check that the admitting account and grant survived.
    async fn verify(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        app: &oauth_apps::Model,
        predecessor: Option<&oauth_tokens::Model>,
    ) -> Result<(), OAuthTokenProtocolError> {
        let mismatch = || {
            OAuthTokenProtocolError::server_error(
                "Persisted OAuth subject or consent differs from expected settlement",
            )
        };
        let user = Users::find_by_id(self.user.id)
            .filter(users::Column::TenantId.eq(app.tenant_id))
            .one(tx)
            .await
            .map_err(|_| mismatch())?;
        if user.as_ref() != Some(&self.user) {
            return Err(mismatch());
        }
        if app.requires_user_consent() {
            let consent =
                OAuthConsents::find_active_consent(tx, app.id, self.user.id, app.tenant_id)
                    .await
                    .map_err(|_| mismatch())?;
            if consent.as_ref() != self.consent.as_ref() {
                return Err(mismatch());
            }
            if let Some(predecessor) = predecessor {
                validate_token_consent_generation(
                    tx,
                    predecessor,
                    self.consent.as_ref().map(|row| row.id),
                )
                .await
                .map_err(|_| mismatch())?;
            }
        }
        Ok(())
    }
}

/// Credential birth/rotation must fence the active tenant before the client.
/// Security-only replay revocations use the app fence separately so that an
/// inactive tenant cannot prevent invalidation of a compromised family.
async fn lock_issuance_oauth_app(
    tx: &sea_orm::DatabaseTransaction,
    app_id: Uuid,
    tenant_id: Uuid,
) -> Result<oauth_apps::Model, OAuthTokenProtocolError> {
    let active = rustok_auth::lock_active_auth_tenant(tx, tenant_id)
        .await
        .map_err(|_| OAuthTokenProtocolError::server_error("Failed to lock OAuth tenant"))?;
    if !active {
        return Err(OAuthTokenProtocolError::invalid_client(
            "OAuth client is unavailable",
        ));
    }
    lock_active_oauth_app(tx, app_id, tenant_id).await
}

async fn lock_active_oauth_app<C>(
    db: &C,
    app_id: Uuid,
    tenant_id: Uuid,
) -> Result<oauth_apps::Model, OAuthTokenProtocolError>
where
    C: ConnectionTrait,
{
    let app = lock_oauth_app_for_mutation(db, app_id, tenant_id)
        .await
        .map_err(|_| OAuthTokenProtocolError::server_error("Failed to lock OAuth client"))?;
    let app =
        app.ok_or_else(|| OAuthTokenProtocolError::invalid_client("OAuth client is unavailable"))?;
    if !app.is_active() {
        return Err(OAuthTokenProtocolError::invalid_client(
            "OAuth client is inactive",
        ));
    }
    Ok(app)
}

async fn lock_active_oauth_subject<C>(
    db: &C,
    tenant_id: Uuid,
    user_id: Uuid,
    credential_issued_at: sea_orm::prelude::DateTimeWithTimeZone,
    require_email_verification: bool,
) -> Result<users::Model, OAuthTokenProtocolError>
where
    C: ConnectionTrait,
{
    let query = || Users::find_by_id(user_id).filter(users::Column::TenantId.eq(tenant_id));
    let user = match db.get_database_backend() {
        DbBackend::Postgres | DbBackend::MySql => {
            query().lock_exclusive().one(db).await.map_err(|_| {
                OAuthTokenProtocolError::server_error("Failed to lock OAuth subject")
            })?
        }
        DbBackend::Sqlite => {
            // The subject id is known. Acquire the SQLite write fence before
            // reading current status/password epoch so issuance cannot act on
            // a stale pre-lock snapshot.
            let locked = users::Entity::update_many()
                .col_expr(
                    users::Column::UpdatedAt,
                    Expr::col(users::Column::UpdatedAt),
                )
                .filter(users::Column::Id.eq(user_id))
                .filter(users::Column::TenantId.eq(tenant_id))
                .exec(db)
                .await
                .map_err(|_| {
                    OAuthTokenProtocolError::server_error("Failed to lock OAuth subject")
                })?;
            if locked.rows_affected != 1 {
                return Err(OAuthTokenProtocolError::invalid_grant(
                    "OAuth subject is unavailable",
                ));
            }
            query().one(db).await.map_err(|_| {
                OAuthTokenProtocolError::server_error("Failed to reload OAuth subject")
            })?
        }
        _ => {
            return Err(OAuthTokenProtocolError::server_error(
                "Unsupported database backend for OAuth token issuance",
            ));
        }
    };
    let user =
        user.ok_or_else(|| OAuthTokenProtocolError::invalid_grant("OAuth subject is unavailable"))?;
    if !user.is_active()
        || user.rejects_delegated_token_issued_at(credential_issued_at.with_timezone(&Utc))
        || (require_email_verification && !user.is_email_verified())
    {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "OAuth subject is inactive, unverified, or its credentials changed",
        ));
    }
    Ok(user)
}

fn ensure_authenticated_client_unchanged(
    authenticated_app: &oauth_apps::Model,
    current_app: &oauth_apps::Model,
) -> Result<(), OAuthTokenProtocolError> {
    // Client authentication also depends on app type (public vs confidential).
    // An unchanged secret hash alone cannot authenticate a changed identity
    // or a client whose required authentication method changed.
    if !current_app.is_active()
        || authenticated_app.id != current_app.id
        || authenticated_app.tenant_id != current_app.tenant_id
        || authenticated_app.client_id != current_app.client_id
        || authenticated_app.app_type != current_app.app_type
        || authenticated_app.client_secret_hash != current_app.client_secret_hash
    {
        return Err(OAuthTokenProtocolError::invalid_client(
            "OAuth client credentials changed during token issuance",
        ));
    }
    Ok(())
}

fn prepare_service_access_token(
    app: &oauth_apps::Model,
    config: &AuthConfig,
    scopes: &[String],
) -> Result<PreparedOAuthTokens, OAuthTokenProtocolError> {
    let granted_permissions = app.parsed_granted_permissions().map_err(|_| {
        OAuthTokenProtocolError::server_error("OAuth app permission policy is invalid")
    })?;
    // Use the same scope projection as the resource server. No token should
    // be stored for a scope that admits none of the client's configured grants.
    let scoped_permissions = restrict_permissions_to_scopes(&granted_permissions, scopes);
    if scoped_permissions.is_empty() {
        return Err(OAuthTokenProtocolError::invalid_scope(
            "Requested scopes allow none of the app's granted permissions",
        ));
    }
    let role = infer_user_role_from_permissions(&scoped_permissions);
    let token_id = Uuid::new_v4();
    let issued = auth::issue_oauth_access_token(
        config,
        OauthAccessTokenInput {
            app_id: app.id,
            tenant_id: app.tenant_id,
            role,
            client_id: app.client_id,
            scopes,
            grant_type: CLIENT_CREDENTIALS_GRANT,
            expires_in_secs: SERVICE_ACCESS_TOKEN_TTL_SECS,
            token_id,
        },
        None,
    )
    .map_err(|_| OAuthTokenProtocolError::server_error("Failed to encode access token"))?;
    let access_model = oauth_tokens::ActiveModel {
        id: Set(token_id),
        app_id: Set(app.id),
        user_id: Set(None),
        tenant_id: Set(app.tenant_id),
        token_hash: Set(auth::hash_refresh_token(&issued.token)),
        family_id: Set(token_id),
        authorization_code_id: Set(None),
        grant_type: Set(CLIENT_CREDENTIALS_GRANT.to_string()),
        token_kind: Set(oauth_tokens::TOKEN_KIND_ACCESS.to_string()),
        consent_granted_at: Set(None),
        scopes: Set(serde_json::to_value(scopes).map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to serialize token scopes")
        })?),
        expires_at: Set(issued.expires_at.into()),
        revoked_at: Set(None),
        last_used_at: Set(None),
        created_at: Set(issued.issued_at.into()),
        updated_at: Set(issued.issued_at.into()),
    };
    Ok(PreparedOAuthTokens {
        access_token: issued.token,
        access_model,
        refresh_token: None,
        refresh_model: None,
        consent_granted_at: None,
        expires_in: SERVICE_ACCESS_TOKEN_TTL_SECS,
    })
}

async fn prepare_user_tokens(
    db: &DatabaseConnection,
    app: &oauth_apps::Model,
    config: &AuthConfig,
    user_id: Uuid,
    scopes: &[String],
    include_refresh_token: bool,
    family: Option<&RefreshTokenFamily>,
    authorization_code_id: Option<Uuid>,
    derived_refresh: Option<String>,
    clock: &OAuthClock<'_>,
) -> Result<PreparedOAuthTokens, OAuthTokenProtocolError> {
    let (_user, consent_granted_at, _) =
        validate_active_subject_and_consent(db, app, app.tenant_id, user_id, scopes).await?;
    let permissions = RbacService::get_user_permissions_authoritative(db, &app.tenant_id, &user_id)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to resolve current user permissions")
        })?;
    let role = infer_user_role_from_permissions(&permissions);
    let now = clock()?;
    let token_id = Uuid::new_v4();
    let (family_id, family_created_at) = match family {
        Some(family) => {
            ensure_refresh_family_live(family, now)?;
            (family.family_id, family.created_at)
        }
        None => (token_id, now),
    };
    let family_deadline = refresh_family_deadline(family_created_at)?;
    remaining_access_lifetime(family_deadline, now, USER_ACCESS_TOKEN_TTL_SECS)?;
    let access_token_id = Uuid::new_v4();
    let issued = auth::issue_oauth_access_token(
        config,
        OauthAccessTokenInput {
            app_id: user_id,
            tenant_id: app.tenant_id,
            role,
            client_id: app.client_id,
            scopes,
            grant_type: AUTHORIZATION_CODE_GRANT,
            expires_in_secs: USER_ACCESS_TOKEN_TTL_SECS,
            token_id: access_token_id,
        },
        Some(family_deadline),
    )
    .map_err(|_| OAuthTokenProtocolError::server_error("Failed to encode access token"))?;
    if issued.issued_at < now {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "OAuth issuance clock moved backwards",
        ));
    }
    let scopes_json = serde_json::to_value(scopes)
        .map_err(|_| OAuthTokenProtocolError::server_error("Failed to serialize token scopes"))?;

    let refresh_token = if include_refresh_token {
        Some(match derived_refresh {
            Some(token) => token,
            None => auth::generate_refresh_token().map_err(|_| {
                OAuthTokenProtocolError::server_error("Failed to generate refresh token")
            })?,
        })
    } else {
        None
    };
    let refresh_hash = refresh_token.as_deref().map(auth::hash_refresh_token);
    // Without a refresh grant the access row roots its own revocation
    // family; with one, it joins the refresh lineage so RFC 7009 and
    // reuse/replay revocation fence every issued credential together.
    let access_family_id = if include_refresh_token {
        family_id
    } else {
        access_token_id
    };
    let access_model = oauth_tokens::ActiveModel {
        id: Set(access_token_id),
        app_id: Set(app.id),
        user_id: Set(Some(user_id)),
        tenant_id: Set(app.tenant_id),
        token_hash: Set(auth::hash_refresh_token(&issued.token)),
        family_id: Set(access_family_id),
        authorization_code_id: Set(authorization_code_id),
        grant_type: Set(AUTHORIZATION_CODE_GRANT.to_string()),
        token_kind: Set(oauth_tokens::TOKEN_KIND_ACCESS.to_string()),
        consent_granted_at: Set(consent_granted_at),
        scopes: Set(scopes_json.clone()),
        expires_at: Set(issued.expires_at.into()),
        revoked_at: Set(None),
        last_used_at: Set(None),
        created_at: Set(issued.issued_at.into()),
        updated_at: Set(issued.issued_at.into()),
    };

    let sliding_deadline = now
        .checked_add_signed(chrono::Duration::days(USER_REFRESH_TOKEN_TTL_DAYS))
        .ok_or_else(|| {
            OAuthTokenProtocolError::server_error("Refresh token expiry is out of range")
        })?;
    let refresh_model = refresh_hash.map(|refresh_hash| {
        let expires_at = sliding_deadline.min(family_deadline);
        oauth_tokens::ActiveModel {
            id: Set(token_id),
            app_id: Set(app.id),
            user_id: Set(Some(user_id)),
            tenant_id: Set(app.tenant_id),
            token_hash: Set(refresh_hash),
            family_id: Set(family_id),
            authorization_code_id: Set(authorization_code_id),
            grant_type: Set(AUTHORIZATION_CODE_GRANT.to_string()),
            token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
            consent_granted_at: Set(consent_granted_at),
            scopes: Set(scopes_json),
            expires_at: Set(expires_at.into()),
            revoked_at: Set(None),
            last_used_at: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
    });

    Ok(PreparedOAuthTokens {
        access_token: issued.token,
        access_model,
        refresh_token,
        refresh_model,
        consent_granted_at,
        expires_in: USER_ACCESS_TOKEN_TTL_SECS,
    })
}

async fn record_exchange_usage(
    tx: &sea_orm::DatabaseTransaction,
    app: &oauth_apps::Model,
    now: chrono::DateTime<Utc>,
) -> Result<oauth_apps::Model, OAuthTokenProtocolError> {
    let used_at = oauth_persisted_timestamp(tx.get_database_backend(), now.into())?;
    OAuthAppService::record_exchange_usage(tx, app, used_at)
        .await
        .map_err(|_| OAuthTokenProtocolError::server_error("OAuth usage settlement unavailable"))
}

// The app lock rules out concurrent writers, not side effects of a later
// token write in this transaction. Do not consume a code or refresh token
// if the same transaction changed its app outside the intended usage update.
async fn verify_exchange_app_and_tenant_settlement(
    tx: &sea_orm::DatabaseTransaction,
    expected: &oauth_apps::Model,
) -> Result<(), OAuthTokenProtocolError> {
    let stored = oauth_apps::Entity::find_by_id(expected.id)
        .filter(oauth_apps::Column::TenantId.eq(expected.tenant_id))
        .one(tx)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to verify OAuth app settlement")
        })?;
    if stored.as_ref() != Some(expected) {
        return Err(OAuthTokenProtocolError::server_error(
            "Persisted OAuth app differs from expected settlement",
        ));
    }
    let tenant = tenants::Entity::find_by_id(expected.tenant_id)
        .filter(tenants::Column::IsActive.eq(true))
        .select_only()
        .column(tenants::Column::Id)
        .into_tuple::<Uuid>()
        .one(tx)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to verify OAuth tenant settlement")
        })?;
    if tenant.is_none() {
        return Err(OAuthTokenProtocolError::server_error(
            "Persisted OAuth tenant differs from expected settlement",
        ));
    }
    Ok(())
}

async fn commit_authorization_code_exchange(
    db: &DatabaseConnection,
    authenticated_app: &oauth_apps::Model,
    code: &oauth_codes::Model,
    prepared: &PreparedOAuthTokens,
    require_email_verification: bool,
    clock: &OAuthClock<'_>,
) -> Result<(), OAuthTokenProtocolError> {
    let tx = db.begin().await.map_err(|_| {
        OAuthTokenProtocolError::server_error("Failed to begin authorization-code exchange")
    })?;
    let current_app = match lock_issuance_oauth_app(&tx, authenticated_app.id, code.tenant_id).await
    {
        Ok(app) => app,
        Err(error) => {
            tx.rollback().await.map_err(|_| {
                OAuthTokenProtocolError::server_error(
                    "Failed to roll back rejected authorization-code exchange",
                )
            })?;
            if error.error == "invalid_client" {
                match revoke_authorization_code_family(db, authenticated_app, code, clock).await {
                    Ok(true) => {
                        return Err(OAuthTokenProtocolError::invalid_grant(
                            "Authorization code is invalid, expired, or already used",
                        ));
                    }
                    Ok(false) => {}
                    Err(replay_error) if replay_error.error == "server_error" => {
                        return Err(replay_error);
                    }
                    Err(_) => {}
                }
            }
            return Err(error);
        }
    };
    ensure_authenticated_client_unchanged(authenticated_app, &current_app)?;
    require_grant(&current_app, AUTHORIZATION_CODE_GRANT)?;
    if prepared.refresh_model.is_some() {
        // Preparation is outside the transaction; a removed refresh grant
        // must not result in a persisted refresh credential.
        require_grant(&current_app, REFRESH_TOKEN_GRANT)?;
    }
    if !registered_redirect_is_allowed(&current_app, &code.redirect_uri) {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Authorization code redirect URI is no longer registered",
        ));
    }
    let code_scopes = code.scopes_list().map_err(|_| {
        OAuthTokenProtocolError::invalid_grant("Authorization code scopes are invalid")
    })?;
    validate_scope_subset(&current_app.scopes_list(), &code_scopes)?;
    let user = lock_active_oauth_subject(
        &tx,
        code.tenant_id,
        code.user_id,
        code.created_at,
        require_email_verification,
    )
    .await?;
    let consent = validate_locked_oauth_consent(
        &tx,
        &current_app,
        code.tenant_id,
        code.user_id,
        &code_scopes,
        prepared.consent_granted_at,
    )
    .await?;
    validate_code_consent_epoch(
        code,
        prepared.consent_granted_at.as_ref(),
        consent.as_ref().map(|row| row.id),
    )?;
    let subject = ExchangeSubject { user, consent };
    validate_prepared_consent_lineage(prepared, Some(code.id))?;

    let now = verify_application_clock(&tx, clock).await?;
    validate_prepared_deadlines(prepared, now, None)?;
    if !consume_authorization_code(&tx, code, now).await? {
        // A concurrent exchange won the CAS. If the code is now marked used,
        // revoke its issued lineage and commit that security effect before
        // reporting invalid_grant. An expired-but-unused code grants nothing.
        let used = oauth_codes::Entity::find_by_id(code.id)
            .filter(oauth_codes::Column::AppId.eq(code.app_id))
            .filter(oauth_codes::Column::TenantId.eq(code.tenant_id))
            .one(&tx)
            .await
            .map_err(|_| {
                OAuthTokenProtocolError::server_error("Failed to inspect authorization code race")
            })?
            .and_then(|stored| stored.used_at)
            .is_some();
        if used {
            revoke_authorization_code_family_in_tx(&tx, code, clock).await?;
            commit_oauth_transaction(tx, "oauth_code_replay_revocation").await?;
        } else {
            tx.rollback().await.map_err(|_| {
                OAuthTokenProtocolError::server_error(
                    "Failed to roll back authorization-code exchange",
                )
            })?;
        }
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Authorization code is invalid, expired, or already used",
        ));
    }
    let expected_app = record_exchange_usage(&tx, &current_app, now).await?;
    persist_prepared_tokens(&tx, prepared).await?;
    verify_consumed_authorization_code(&tx, code, now).await?;
    verify_exchange_app_and_tenant_settlement(&tx, &expected_app).await?;
    subject.verify(&tx, &expected_app, None).await?;
    let now = verify_application_clock(&tx, clock).await?;
    validate_prepared_deadlines(prepared, now, None)?;

    commit_oauth_transaction(tx, "oauth_code_exchange").await
}

#[derive(Debug)]
struct OAuthRecoveryWindow {
    rotated_at: chrono::DateTime<Utc>,
    deadline: chrono::DateTime<Utc>,
    // Recovery returns the already committed refresh bearer, not the
    // transient prepared refresh row with a newly generated ID.
    successor: oauth_tokens::Model,
}

impl OAuthRecoveryWindow {
    fn ensure_live(&self, now: chrono::DateTime<Utc>) -> Result<(), OAuthTokenProtocolError> {
        if now < self.rotated_at || now >= self.deadline {
            return Err(OAuthTokenProtocolError::invalid_grant(
                "OAuth refresh recovery expired",
            ));
        }
        Ok(())
    }
}

/// Resolve only the hash-matched, still-live successor of this operation.
/// The caller holds the canonical app and subject mutation locks.
async fn recover_refresh_in_tx(
    db: &sea_orm::DatabaseTransaction,
    app: &oauth_apps::Model,
    stale: &oauth_tokens::Model,
    family: &RefreshTokenFamily,
    prepared: &PreparedOAuthTokens,
    subject: &ExchangeSubject,
    clock: &OAuthClock<'_>,
) -> Result<OAuthRecoveryWindow, OAuthTokenProtocolError> {
    let invalid = || OAuthTokenProtocolError::invalid_grant("OAuth refresh recovery unavailable");
    let rotated_at = committed_refresh_rotation_at(stale).ok_or_else(invalid)?;
    let now = verify_application_clock(db, clock).await?;
    if !within_refresh_rotation_grace(stale, now) {
        return Err(invalid());
    }
    let candidate = prepared.refresh_model.as_ref().ok_or_else(invalid)?;
    let (Set(hash), Set(scopes)) = (&candidate.token_hash, &prepared.access_model.scopes) else {
        return Err(OAuthTokenProtocolError::server_error(
            "Missing OAuth refresh recovery candidate",
        ));
    };
    let successor = OAuthTokens::find()
        .filter(oauth_tokens::Column::TokenHash.eq(hash))
        .filter(oauth_tokens::Column::AppId.eq(stale.app_id))
        .filter(oauth_tokens::Column::TenantId.eq(stale.tenant_id))
        .filter(oauth_tokens::Column::UserId.eq(stale.user_id))
        .filter(oauth_tokens::Column::GrantType.eq(AUTHORIZATION_CODE_GRANT))
        .filter(oauth_tokens::Column::TokenKind.eq(oauth_tokens::TOKEN_KIND_REFRESH))
        .filter(oauth_tokens::Column::FamilyId.eq(family.family_id))
        .filter(oauth_tokens::Column::RevokedAt.is_null())
        .filter(oauth_tokens::Column::ExpiresAt.gt(now))
        .one(db)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to resolve OAuth refresh successor")
        })?
        .ok_or_else(invalid)?;
    if successor.id == stale.id
        || successor.created_at < stale.created_at
        || successor.authorization_code_id != stale.authorization_code_id
        || successor.consent_granted_at != stale.consent_granted_at
        || &successor.scopes != scopes
    {
        return Err(invalid());
    }
    let successor_family = resolve_refresh_family(db, &successor, clock).await?;
    if successor_family.family_id != family.family_id
        || successor_family.created_at != family.created_at
    {
        return Err(invalid());
    }
    let absolute_deadline = refresh_family_deadline(family.created_at)?;
    if successor.expires_at.with_timezone(&Utc) > absolute_deadline {
        return Err(invalid());
    }
    let window = OAuthRecoveryWindow {
        rotated_at,
        deadline: rotated_at
            .checked_add_signed(chrono::Duration::seconds(OAUTH_REFRESH_REUSE_GRACE_SECONDS))
            .ok_or_else(invalid)?
            .min(successor.expires_at.with_timezone(&Utc))
            .min(absolute_deadline),
        successor: successor.clone(),
    };
    let now = verify_application_clock(db, clock).await?;
    window.ensure_live(now)?;
    ensure_single_unrevoked_refresh(db, &successor, family.family_id).await?;
    let now = verify_application_clock(db, clock).await?;
    window.ensure_live(now)?;
    validate_prepared_deadlines(prepared, now, Some(absolute_deadline))?;
    // Fresh access JWT, same refresh bearer. Never insert the prepared
    // refresh model or update the successor's lifetime during recovery.
    prepared
        .access_model
        .clone()
        .insert(db)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to register recovered OAuth access token")
        })?;
    // The access insert must not change or remove the proven refresh head.
    // Re-read the exact persisted successor before settling recovery.
    ensure_single_unrevoked_refresh(db, &successor, family.family_id).await?;
    verify_prepared_token_row(db, &prepared.access_model).await?;
    verify_oauth_token_row(db, stale).await?;
    verify_exchange_app_and_tenant_settlement(db, app).await?;
    subject.verify(db, app, Some(stale)).await?;
    let now = verify_application_clock(db, clock).await?;
    window.ensure_live(now)?;
    validate_prepared_deadlines(prepared, now, Some(absolute_deadline))?;
    Ok(window)
}

async fn commit_refresh_rotation(
    db: &DatabaseConnection,
    authenticated_app: &oauth_apps::Model,
    current: &oauth_tokens::Model,
    prepared: &PreparedOAuthTokens,
    require_email_verification: bool,
    allow_recovery: bool,
    clock: &OAuthClock<'_>,
) -> Result<Option<OAuthRecoveryWindow>, OAuthTokenProtocolError> {
    let tx = db.begin().await.map_err(|_| {
        OAuthTokenProtocolError::server_error("Failed to begin refresh-token rotation")
    })?;
    let current_app =
        match lock_issuance_oauth_app(&tx, authenticated_app.id, current.tenant_id).await {
            Ok(app) => app,
            Err(error) => {
                tx.rollback().await.map_err(|_| {
                    OAuthTokenProtocolError::server_error(
                        "Failed to roll back rejected refresh-token issuance",
                    )
                })?;
                // Proof-bearing requests reach this function only after
                // admission of a live predecessor or a rotation in grace.
                // Losing tenant/client admission cannot turn that request
                // into a fresh post-grace replay. New presentations are
                // classified in validate_refresh_token instead.
                if error.error == "invalid_client" && !allow_recovery {
                    match detect_oauth_refresh_reuse(
                        db,
                        authenticated_app,
                        current.tenant_id,
                        &current.token_hash,
                        clock,
                    )
                    .await
                    {
                        Ok(true) => {
                            return Err(OAuthTokenProtocolError::invalid_grant(
                                "Refresh token is invalid, expired, or already used",
                            ));
                        }
                        Ok(false) => {}
                        Err(replay_error) if replay_error.error == "server_error" => {
                            return Err(replay_error);
                        }
                        Err(_) => {}
                    }
                }
                return Err(error);
            }
        };
    ensure_authenticated_client_unchanged(authenticated_app, &current_app)?;
    require_grant(&current_app, REFRESH_TOKEN_GRANT)?;
    validate_scope_subset(&current_app.scopes_list(), &current.scopes_list())?;
    let user_id = current.user_id.ok_or_else(|| {
        OAuthTokenProtocolError::invalid_grant("Refresh token has no associated user")
    })?;
    let user = lock_active_oauth_subject(
        &tx,
        current.tenant_id,
        user_id,
        current.created_at,
        require_email_verification,
    )
    .await?;
    let consent = validate_locked_oauth_consent(
        &tx,
        &current_app,
        current.tenant_id,
        user_id,
        &current.scopes_list(),
        current.consent_granted_at,
    )
    .await?;
    validate_token_consent_generation(&tx, current, consent.as_ref().map(|row| row.id)).await?;
    let subject = ExchangeSubject { user, consent };
    validate_prepared_consent_lineage(prepared, current.authorization_code_id)?;

    if prepared.consent_granted_at != current.consent_granted_at {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "OAuth consent changed during refresh preparation",
        ));
    }
    let stored = OAuthTokens::find_by_id(current.id)
        .filter(oauth_tokens::Column::AppId.eq(current.app_id))
        .filter(oauth_tokens::Column::TenantId.eq(current.tenant_id))
        .filter(oauth_tokens::Column::TokenKind.eq(oauth_tokens::TOKEN_KIND_REFRESH))
        .one(&tx)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to reload OAuth refresh credential")
        })?
        .ok_or_else(|| {
            OAuthTokenProtocolError::invalid_grant("OAuth refresh credential unavailable")
        })?;
    // Only consumption/revocation metadata may change since preflight.
    let mut expected = current.clone();
    expected.revoked_at = stored.revoked_at;
    expected.last_used_at = stored.last_used_at;
    expected.updated_at = stored.updated_at;
    if expected != stored {
        return Err(OAuthTokenProtocolError::invalid_grant(
            "OAuth refresh credential changed",
        ));
    }
    let family = resolve_refresh_family(&tx, &stored, clock).await?;
    let now = verify_application_clock(&tx, clock).await?;
    ensure_refresh_family_live(&family, now)?;
    validate_prepared_deadlines(
        prepared,
        now,
        Some(refresh_family_deadline(family.created_at)?),
    )?;
    ensure_single_unrevoked_refresh(&tx, &stored, family.family_id).await?;
    if stored.revoked_at.is_some() && allow_recovery {
        // Preflight admitted a live predecessor or a rotated one in grace.
        // If the request ages out while waiting, refuse recovery without
        // converting the admitted request into theft evidence. New post-grace
        // presentations are handled by validate_refresh_token at admission.
        let window = recover_refresh_in_tx(
            &tx,
            &current_app,
            &stored,
            &family,
            prepared,
            &subject,
            clock,
        )
        .await?;
        commit_oauth_transaction(tx, "oauth_refresh_recovery").await?;
        window.ensure_live(clock()?)?;
        return Ok(Some(window));
    }
    // The lineage queries can consume the last portion of the lifetime.
    let now = verify_application_clock(&tx, clock).await?;
    ensure_refresh_family_live(&family, now)?;
    validate_prepared_deadlines(
        prepared,
        now,
        Some(refresh_family_deadline(family.created_at)?),
    )?;
    let consumed = OAuthTokens::update_many()
        .col_expr(oauth_tokens::Column::RevokedAt, Expr::value(now))
        .col_expr(oauth_tokens::Column::LastUsedAt, Expr::value(now))
        .col_expr(oauth_tokens::Column::UpdatedAt, Expr::value(now))
        .filter(oauth_tokens::Column::Id.eq(current.id))
        .filter(oauth_tokens::Column::TokenHash.eq(&current.token_hash))
        .filter(oauth_tokens::Column::AppId.eq(current.app_id))
        .filter(oauth_tokens::Column::TenantId.eq(current.tenant_id))
        .filter(oauth_tokens::Column::TokenKind.eq(oauth_tokens::TOKEN_KIND_REFRESH))
        .filter(oauth_tokens::Column::RevokedAt.is_null())
        .filter(oauth_tokens::Column::CreatedAt.lte(now))
        .filter(oauth_tokens::Column::ExpiresAt.gt(now))
        .exec(&tx)
        .await
        .map_err(|_| OAuthTokenProtocolError::server_error("Failed to consume refresh token"))?;
    if consumed.rows_affected != 1 {
        tx.rollback().await.map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to roll back refresh-token rotation")
        })?;
        // A lost CAS is not a fresh presentation of a proof-bearing
        // credential; preserve the admission decision even if grace elapsed.
        if !allow_recovery {
            detect_oauth_refresh_reuse(
                db,
                authenticated_app,
                current.tenant_id,
                &current.token_hash,
                clock,
            )
            .await?;
        }
        return Err(OAuthTokenProtocolError::invalid_grant(
            "Refresh token is invalid, expired, or already used",
        ));
    }

    let expected_app = record_exchange_usage(&tx, &current_app, now).await?;
    persist_prepared_tokens(&tx, prepared).await?;
    // A successful CAS is not evidence that the final predecessor row
    // retained the rotation markers after both replacement inserts.
    let consumed_at = oauth_persisted_timestamp(tx.get_database_backend(), now.into())?;
    let mut consumed = stored;
    consumed.revoked_at = Some(consumed_at);
    consumed.last_used_at = Some(consumed_at);
    consumed.updated_at = consumed_at;
    verify_oauth_token_row(&tx, &consumed).await?;
    verify_exchange_app_and_tenant_settlement(&tx, &expected_app).await?;
    subject.verify(&tx, &expected_app, Some(&consumed)).await?;
    let now = verify_application_clock(&tx, clock).await?;
    validate_prepared_deadlines(
        prepared,
        now,
        Some(refresh_family_deadline(family.created_at)?),
    )?;
    commit_oauth_transaction(tx, "oauth_refresh_rotation").await?;
    Ok(None)
}

async fn consume_authorization_code<C>(
    db: &C,
    code: &oauth_codes::Model,
    now: chrono::DateTime<Utc>,
) -> Result<bool, OAuthTokenProtocolError>
where
    C: ConnectionTrait,
{
    let consumed = oauth_codes::Entity::update_many()
        .col_expr(oauth_codes::Column::UsedAt, Expr::value(now))
        .filter(oauth_codes::Column::Id.eq(code.id))
        .filter(oauth_codes::Column::AppId.eq(code.app_id))
        .filter(oauth_codes::Column::TenantId.eq(code.tenant_id))
        .filter(oauth_codes::Column::UsedAt.is_null())
        .filter(oauth_codes::Column::CreatedAt.lte(now))
        .filter(oauth_codes::Column::ExpiresAt.gt(now))
        .exec(db)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to consume authorization code")
        })?;

    Ok(consumed.rows_affected == 1)
}

// PostgreSQL stores timestamp-with-time-zone values at microsecond precision.
// Normalize only newly supplied timestamps, never relax the equality check
// for a row read from the database. SQLite preserves the supplied precision.
fn oauth_persisted_timestamp(
    backend: DbBackend,
    value: chrono::DateTime<chrono::FixedOffset>,
) -> Result<chrono::DateTime<chrono::FixedOffset>, OAuthTokenProtocolError> {
    match backend {
        DbBackend::Postgres => {
            chrono::DateTime::<Utc>::from_timestamp_micros(value.timestamp_micros())
                .map(|at| at.fixed_offset())
                .ok_or_else(|| {
                    OAuthTokenProtocolError::server_error("Invalid OAuth settlement timestamp")
                })
        }
        DbBackend::Sqlite => Ok(value),
        _ => Err(OAuthTokenProtocolError::server_error(
            "Unsupported OAuth settlement database",
        )),
    }
}

async fn verify_oauth_token_row(
    db: &impl ConnectionTrait,
    expected: &oauth_tokens::Model,
) -> Result<(), OAuthTokenProtocolError> {
    let stored = OAuthTokens::find_by_id(expected.id)
        .filter(oauth_tokens::Column::AppId.eq(expected.app_id))
        .filter(oauth_tokens::Column::TenantId.eq(expected.tenant_id))
        .one(db)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to verify OAuth token settlement")
        })?;
    if stored.as_ref() != Some(expected) {
        return Err(OAuthTokenProtocolError::server_error(
            "Persisted OAuth token differs from expected settlement",
        ));
    }
    Ok(())
}

fn expected_prepared_token_row(
    backend: DbBackend,
    prepared: &oauth_tokens::ActiveModel,
) -> Result<oauth_tokens::Model, OAuthTokenProtocolError> {
    let mut expected: oauth_tokens::Model = prepared.clone().try_into_model().map_err(|_| {
        OAuthTokenProtocolError::server_error("Incomplete prepared OAuth token settlement")
    })?;
    expected.created_at = oauth_persisted_timestamp(backend, expected.created_at)?;
    expected.updated_at = oauth_persisted_timestamp(backend, expected.updated_at)?;
    expected.expires_at = oauth_persisted_timestamp(backend, expected.expires_at)?;
    Ok(expected)
}

async fn verify_prepared_token_row(
    db: &impl ConnectionTrait,
    prepared: &oauth_tokens::ActiveModel,
) -> Result<(), OAuthTokenProtocolError> {
    let expected = expected_prepared_token_row(db.get_database_backend(), prepared)?;
    verify_oauth_token_row(db, &expected).await
}

/// A single transaction snapshot brackets every post-commit authority read.
/// This is intentionally read-only, with no row locks or durable clock writes.
/// Failure withholds a response; it does not undo the already settled grant.
async fn revalidate_oauth_publication(
    db: &DatabaseConnection,
    authenticated_app: &oauth_apps::Model,
    prepared: &PreparedOAuthTokens,
    recovery: Option<&OAuthRecoveryWindow>,
    require_email_verification: bool,
    clock: &OAuthClock<'_>,
) -> Result<(), OAuthTokenProtocolError> {
    use crate::models::tenants;
    use sea_orm::{AccessMode, IsolationLevel};

    let unavailable =
        |_| OAuthTokenProtocolError::server_error("OAuth publication state unavailable");
    let changed =
        || OAuthTokenProtocolError::invalid_grant("OAuth credential is no longer current");
    let tx = match db.get_database_backend() {
        DbBackend::Postgres => {
            db.begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
        }
        // SQLite holds its read snapshot for the transaction; no write fence.
        DbBackend::Sqlite => db.begin().await,
        _ => {
            return Err(OAuthTokenProtocolError::server_error(
                "Unsupported OAuth publication database",
            ));
        }
    }
    .map_err(unavailable)?;

    let tenant = tenants::Entity::find_by_id(authenticated_app.tenant_id)
        .one(&tx)
        .await
        .map_err(unavailable)?
        .filter(|tenant| tenant.is_active)
        .ok_or_else(|| OAuthTokenProtocolError::invalid_client("OAuth tenant is unavailable"))?;
    let app = oauth_apps::Entity::find_by_id(authenticated_app.id)
        .filter(oauth_apps::Column::TenantId.eq(tenant.id))
        .one(&tx)
        .await
        .map_err(unavailable)?
        .ok_or_else(|| OAuthTokenProtocolError::invalid_client("OAuth client is unavailable"))?;
    ensure_authenticated_client_unchanged(authenticated_app, &app)?;

    let access = expected_prepared_token_row(db.get_database_backend(), &prepared.access_model)?;
    let refresh = match recovery {
        Some(window) => Some(window.successor.clone()),
        None => prepared
            .refresh_model
            .as_ref()
            .map(|model| expected_prepared_token_row(db.get_database_backend(), model))
            .transpose()?,
    };
    let scopes = access.decoded_scopes().map_err(|_| changed())?;
    validate_scope_subset(&app.scopes_list(), &scopes)?;
    if access.app_id != app.id
        || access.tenant_id != tenant.id
        || access.token_kind != oauth_tokens::TOKEN_KIND_ACCESS
    {
        return Err(changed());
    }
    match access.user_id {
        Some(user_id) => {
            require_grant(&app, AUTHORIZATION_CODE_GRANT)?;
            let user = Users::find_by_id(user_id)
                .filter(users::Column::TenantId.eq(tenant.id))
                .one(&tx)
                .await
                .map_err(unavailable)?
                .ok_or_else(changed)?;
            if !user.is_active()
                || user.rejects_delegated_token_issued_at(access.created_at.with_timezone(&Utc))
                || (require_email_verification && !user.is_email_verified())
            {
                return Err(changed());
            }
            // The same consent scope/epoch and consumed-code checks used
            // under issuance locks also apply inside this coherent snapshot.
            let consent = validate_locked_oauth_consent(
                &tx,
                &app,
                tenant.id,
                user_id,
                &scopes,
                access.consent_granted_at,
            )
            .await?;
            validate_token_consent_generation(&tx, &access, consent.map(|row| row.id)).await?;
        }
        None => {
            require_grant(&app, CLIENT_CREDENTIALS_GRANT)?;
            if refresh.is_some() {
                return Err(changed());
            }
        }
    }

    for expected in std::iter::once(&access).chain(refresh.iter()) {
        let stored = OAuthTokens::find_by_id(expected.id)
            .filter(oauth_tokens::Column::AppId.eq(app.id))
            .filter(oauth_tokens::Column::TenantId.eq(tenant.id))
            .one(&tx)
            .await
            .map_err(unavailable)?
            .ok_or_else(changed)?;
        if stored != *expected || stored.revoked_at.is_some() {
            return Err(changed());
        }
    }
    if let Some(refresh) = &refresh {
        require_grant(&app, REFRESH_TOKEN_GRANT)?;
        if refresh.token_kind != oauth_tokens::TOKEN_KIND_REFRESH
            || refresh.user_id != access.user_id
            || refresh.app_id != access.app_id
            || refresh.tenant_id != access.tenant_id
            || refresh.family_id != access.family_id
            || refresh.authorization_code_id != access.authorization_code_id
            || refresh.consent_granted_at != access.consent_granted_at
            || refresh.scopes != access.scopes
        {
            return Err(changed());
        }
        ensure_single_unrevoked_refresh(&tx, refresh, refresh.family_id).await?;
    }
    // Close the read snapshot before the local publication gates. No
    // credential or business state was written by this transaction.
    tx.rollback().await.map_err(unavailable)?;
    let now = clock()?;
    validate_prepared_deadlines(prepared, now, None)?;
    if let Some(refresh) = refresh
        && (refresh.created_at.with_timezone(&Utc) > now
            || refresh.expires_at.with_timezone(&Utc) <= now)
    {
        return Err(changed());
    }
    if let Some(window) = recovery {
        window.ensure_live(now)?;
    }
    Ok(())
}

async fn verify_consumed_authorization_code(
    db: &impl ConnectionTrait,
    code: &oauth_codes::Model,
    used_at: chrono::DateTime<Utc>,
) -> Result<(), OAuthTokenProtocolError> {
    let mut expected = code.clone();
    expected.used_at = Some(oauth_persisted_timestamp(
        db.get_database_backend(),
        used_at.into(),
    )?);
    let stored = oauth_codes::Entity::find_by_id(code.id)
        .filter(oauth_codes::Column::AppId.eq(code.app_id))
        .filter(oauth_codes::Column::TenantId.eq(code.tenant_id))
        .one(db)
        .await
        .map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to verify authorization code settlement")
        })?;
    if stored.as_ref() != Some(&expected) {
        return Err(OAuthTokenProtocolError::server_error(
            "Persisted authorization code differs from expected settlement",
        ));
    }
    Ok(())
}

async fn persist_prepared_tokens(
    db: &sea_orm::DatabaseTransaction,
    prepared: &PreparedOAuthTokens,
) -> Result<(), OAuthTokenProtocolError> {
    // A fresh family must insert its refresh root before its access row.
    // Both writes remain inside the caller's one-shot transaction.
    if let Some(model) = prepared.refresh_model.clone() {
        model.insert(db).await.map_err(|_| {
            OAuthTokenProtocolError::server_error("Failed to persist replacement refresh token")
        })?;
    }
    prepared
        .access_model
        .clone()
        .insert(db)
        .await
        .map_err(|_| OAuthTokenProtocolError::server_error("Failed to persist access token"))?;
    // Read after both inserts, not from INSERT RETURNING: a later write or
    // an AFTER trigger may have modified or deleted the earlier row.
    verify_prepared_token_row(db, &prepared.access_model).await?;
    if let Some(model) = &prepared.refresh_model {
        verify_prepared_token_row(db, model).await?;
    }
    Ok(())
}

fn required<'a>(
    value: Option<&'a str>,
    description: &'static str,
) -> Result<&'a str, OAuthTokenProtocolError> {
    value
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| OAuthTokenProtocolError::invalid_request(description))
}

#[cfg(test)]
mod tests {
    use super::{
        ClientAuthentication, OAuthClientOperation, PreparedOAuthTokens, REFRESH_TOKEN_GRANT,
        USER_REFRESH_FAMILY_ABSOLUTE_LIFETIME_DAYS, authenticate_client, commit_refresh_rotation,
        lock_active_oauth_subject, refresh_family_deadline, registered_redirect_is_allowed,
        require_grant, resolve_client, scopes_for_refresh, validate_requested_scopes,
    };
    use crate::models::{
        oauth_apps, oauth_authorization_codes as oauth_codes, oauth_consents, oauth_tokens,
        tenants, users,
    };
    use chrono::Utc;
    use rustok_auth::TokenRequest;
    use sea_orm::{
        ActiveModelTrait, ColumnTrait, ConnectionTrait, Database, EntityTrait, PaginatorTrait,
        QueryFilter, Schema, Set, TransactionTrait, prelude::DateTimeWithTimeZone,
    };
    use uuid::Uuid;

    fn test_clock() -> Result<chrono::DateTime<Utc>, super::OAuthTokenProtocolError> {
        Ok(Utc::now())
    }

    #[tokio::test]
    async fn issuance_rejects_inactive_tenant_before_reading_client() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(tenants::Entity)))
            .await
            .expect("tenants table");
        let mut tenant = tenants::ActiveModel::new("Inactive OAuth tenant", "inactive-oauth");
        tenant.is_active = Set(false);
        let tenant = tenant.insert(&db).await.expect("tenant");

        // No oauth_apps table: an inactive or missing tenant must fail before
        // any app lookup or credential write can occur.
        for tenant_id in [tenant.id, Uuid::new_v4()] {
            let tx = db.begin().await.expect("begin issuance");
            let error = super::lock_issuance_oauth_app(&tx, Uuid::new_v4(), tenant_id)
                .await
                .expect_err("inactive or missing tenant must reject issuance");
            assert_eq!(error.error, "invalid_client");
            tx.rollback().await.expect("rollback issuance");
        }
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_issuance_rechecks_tenant_after_concurrent_deactivation() {
        use sea_orm::{DbBackend, IsolationLevel};
        use std::time::Duration;

        let db = Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("oauth_tenant_admission_{}", Uuid::new_v4().simple());
        let tenant_id = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema};
             CREATE TABLE {schema}.tenants (id UUID PRIMARY KEY, is_active BOOLEAN NOT NULL);
             INSERT INTO {schema}.tenants VALUES ('{tenant_id}', TRUE)"
        ))
        .await
        .unwrap();

        let deactivation = db.begin().await.unwrap();
        deactivation
            .execute_unprepared(&format!(
                "UPDATE {schema}.tenants SET is_active = FALSE WHERE id = '{tenant_id}'"
            ))
            .await
            .unwrap();

        let worker_db = db.clone();
        let worker_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut worker = tokio::spawn(async move {
            let tx = worker_db
                .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                .await
                .unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {worker_schema}"))
                .await
                .unwrap();
            ready_tx.send(()).unwrap();
            // No app table in this isolated schema: touching it before the
            // tenant fence would produce a database error, not invalid_client.
            let result = super::lock_issuance_oauth_app(&tx, Uuid::new_v4(), tenant_id).await;
            tx.rollback().await.unwrap();
            result
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut worker)
                .await
                .is_err()
        );
        deactivation.commit().await.unwrap();
        let error = tokio::time::timeout(Duration::from_secs(5), worker)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(error.error, "invalid_client");
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn oauth_subject_lock_requires_verified_email_when_enabled() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(tenants::Entity)))
            .await
            .expect("tenants table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(users::Entity)))
            .await
            .expect("users table");

        let tenant = tenants::ActiveModel::new("Email verification tenant", "email-verification")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "unverified@example.com", "hash")
            .insert(&db)
            .await
            .expect("unverified user");

        let tx = db
            .begin()
            .await
            .expect("begin unverified subject transaction");
        let error = lock_active_oauth_subject(&tx, tenant.id, user.id, user.created_at, true)
            .await
            .expect_err("unverified OAuth subjects must be rejected");
        assert_eq!(error.error, "invalid_grant");
        tx.rollback()
            .await
            .expect("rollback unverified subject transaction");

        users::ActiveModel {
            id: Set(user.id),
            email_verified_at: Set(Some(Utc::now().into())),
            ..Default::default()
        }
        .update(&db)
        .await
        .expect("verify user");

        let tx = db
            .begin()
            .await
            .expect("begin verified subject transaction");
        lock_active_oauth_subject(&tx, tenant.id, user.id, user.created_at, true)
            .await
            .expect("verified OAuth subject must be accepted");
        tx.rollback()
            .await
            .expect("rollback verified subject transaction");
    }

    #[tokio::test]
    async fn first_party_pkce_does_not_require_secret_even_when_ssr_secret_exists() {
        let mut app = app(
            serde_json::json!(["profile"]),
            serde_json::json!(["authorization_code", "refresh_token", "client_credentials"]),
        );
        app.app_type = "first_party".to_string();
        app.client_secret_hash = Some("stored-ssr-secret-hash".to_string());

        assert_eq!(
            authenticate_client(&app, None, OAuthClientOperation::DelegatedExchange,)
                .await
                .unwrap(),
            ClientAuthentication::Public
        );
    }

    #[tokio::test]
    async fn first_party_client_credentials_requires_a_provisioned_secret() {
        let mut app = app(
            serde_json::json!(["profile"]),
            serde_json::json!(["authorization_code", "refresh_token", "client_credentials"]),
        );
        app.app_type = "first_party".to_string();
        app.client_secret_hash = None;

        assert!(
            authenticate_client(&app, None, OAuthClientOperation::ClientCredentials,)
                .await
                .is_err()
        );
    }

    #[test]
    fn revocation_policy_distinguishes_public_and_confidential_admission() {
        use super::client_authentication_policy;

        let mut client = app(serde_json::json!(["profile"]), serde_json::json!([]));
        for (kind, has_hash, supplies_secret, expected) in [
            (
                "first_party",
                true,
                false,
                Some(ClientAuthentication::Public),
            ),
            (
                "first_party",
                true,
                true,
                Some(ClientAuthentication::Confidential),
            ),
            ("mobile", false, false, Some(ClientAuthentication::Public)),
            (
                "service",
                false,
                false,
                Some(ClientAuthentication::Confidential),
            ),
            (
                "third_party",
                false,
                false,
                Some(ClientAuthentication::Public),
            ),
            (
                "third_party",
                true,
                false,
                Some(ClientAuthentication::Confidential),
            ),
            ("embedded", false, false, None),
        ] {
            client.app_type = kind.to_string();
            client.client_secret_hash = has_hash.then(|| "credential-fixture".to_string());
            assert_eq!(
                client_authentication_policy(
                    &client,
                    OAuthClientOperation::Revocation,
                    supplies_secret,
                )
                .ok(),
                expected,
                "{kind}"
            );
        }
    }

    #[test]
    fn grant_types_are_enforced_against_application_type_at_exchange_time() {
        let mut third_party = app(
            serde_json::json!(["catalog:read"]),
            serde_json::json!(["client_credentials"]),
        );
        third_party.app_type = "third_party".to_string();
        assert!(require_grant(&third_party, "client_credentials").is_err());

        let mut mobile = third_party.clone();
        mobile.app_type = "mobile".to_string();
        assert!(require_grant(&mobile, "client_credentials").is_err());

        let mut service = third_party;
        service.app_type = "service".to_string();
        service.grant_types = serde_json::json!(["authorization_code"]);
        assert!(require_grant(&service, "authorization_code").is_err());

        let mut first_party = app(
            serde_json::json!(["catalog:read"]),
            serde_json::json!(["authorization_code", "refresh_token", "client_credentials"]),
        );
        first_party.app_type = "first_party".to_string();
        assert!(require_grant(&first_party, "authorization_code").is_ok());
        assert!(require_grant(&first_party, "client_credentials").is_ok());
    }

    fn app(scopes: serde_json::Value, grants: serde_json::Value) -> oauth_apps::Model {
        let now: DateTimeWithTimeZone = chrono::Utc::now().into();
        oauth_apps::Model {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            name: "test".to_string(),
            slug: "test".to_string(),
            description: None,
            app_type: "third_party".to_string(),
            icon_url: None,
            client_id: Uuid::new_v4(),
            client_secret_hash: Some("hash".to_string()),
            redirect_uris: serde_json::json!([]),
            scopes,
            grant_types: grants,
            granted_permissions: serde_json::json!([]),
            manifest_ref: None,
            auto_created: false,
            is_active: true,
            revoked_at: None,
            last_used_at: None,
            metadata: serde_json::json!({}),
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn persisted_redirects_cannot_bypass_registration_policy() {
        let mut client = app(
            serde_json::json!(["openid"]),
            serde_json::json!(["authorization_code"]),
        );
        let unsafe_uris = [
            "javascript:alert(1)",
            "https://user:password@example.com/callback",
            "http://example.com/callback",
            "https://example.com/callback?%63ode=bad",
            "https://example.com/callback#fragment",
            "http://localhost:3000/callback",
        ];
        client.redirect_uris = serde_json::json!(unsafe_uris);
        for uri in unsafe_uris {
            assert!(!registered_redirect_is_allowed(&client, uri), "{uri}");
        }
        let loopback = "http://localhost:3000/callback";
        client.app_type = "first_party".into();
        client.metadata = serde_json::json!({"public_url": "http://localhost:3000"});
        assert!(!registered_redirect_is_allowed(&client, loopback));
        client.auto_created = true;
        client.manifest_ref = Some("manifest".into());
        assert!(registered_redirect_is_allowed(&client, loopback));
        client.metadata = serde_json::json!({"public_url": "https://example.com"});
        assert!(!registered_redirect_is_allowed(&client, loopback));
        client.app_type = "mobile".into();
        assert!(registered_redirect_is_allowed(&client, loopback));
        assert!(!registered_redirect_is_allowed(
            &client,
            "http://localhost:3000/other"
        ));
    }

    #[test]
    fn authenticated_client_snapshot_rejects_identity_and_policy_drift() {
        let original = app(
            serde_json::json!(["profile"]),
            serde_json::json!(["authorization_code", "refresh_token"]),
        );
        assert!(super::ensure_authenticated_client_unchanged(&original, &original).is_ok());

        let mut changed = original.clone();
        changed.app_type = "mobile".to_string();
        assert_eq!(
            super::ensure_authenticated_client_unchanged(&original, &changed)
                .unwrap_err()
                .error,
            "invalid_client"
        );
        let mut changed = original.clone();
        changed.client_id = Uuid::new_v4();
        assert!(super::ensure_authenticated_client_unchanged(&original, &changed).is_err());
        let mut changed = original.clone();
        changed.tenant_id = Uuid::new_v4();
        assert!(super::ensure_authenticated_client_unchanged(&original, &changed).is_err());
        let mut changed = original.clone();
        changed.id = Uuid::new_v4();
        assert!(super::ensure_authenticated_client_unchanged(&original, &changed).is_err());
        let mut changed = original.clone();
        changed.client_secret_hash = None;
        assert!(super::ensure_authenticated_client_unchanged(&original, &changed).is_err());
        let mut changed = original.clone();
        changed.is_active = false;
        assert!(super::ensure_authenticated_client_unchanged(&original, &changed).is_err());
    }

    #[tokio::test]
    async fn authorization_code_consumption_requires_current_validity_interval() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        // Isolate the consumption CAS from unrelated user/app fixtures.
        db.execute_unprepared(
            r#"CREATE TABLE oauth_authorization_codes (
                id TEXT PRIMARY KEY NOT NULL,
                app_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                tenant_id TEXT NOT NULL,
                code_hash TEXT NOT NULL,
                consent_id TEXT NULL,
                redirect_uri TEXT NOT NULL,
                scopes TEXT NOT NULL,
                code_challenge TEXT NOT NULL,
                code_challenge_method TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                used_at TEXT NULL,
                created_at TEXT NOT NULL
            )"#,
        )
        .await
        .expect("authorization codes table");
        // Use exact seconds so database timestamp precision cannot affect boundaries.
        let now = chrono::DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        for (created, expires, admissible) in [
            (
                now + chrono::Duration::seconds(1),
                now + chrono::Duration::minutes(1),
                false,
            ),
            (now - chrono::Duration::minutes(1), now, false),
            (now, now + chrono::Duration::minutes(1), true),
        ] {
            let code = oauth_codes::ActiveModel {
                id: Set(Uuid::new_v4()),
                app_id: Set(Uuid::new_v4()),
                user_id: Set(Uuid::new_v4()),
                tenant_id: Set(Uuid::new_v4()),
                code_hash: Set(Uuid::new_v4().to_string()),
                consent_id: Set(None),
                redirect_uri: Set("https://example.com/callback".to_string()),
                scopes: Set(serde_json::json!(["openid"])),
                code_challenge: Set("challenge".to_string()),
                code_challenge_method: Set("S256".to_string()),
                expires_at: Set(expires.into()),
                used_at: Set(None),
                created_at: Set(created.into()),
            }
            .insert(&db)
            .await
            .expect("insert authorization code");
            assert_eq!(code.is_active_at(now), admissible);
            assert_eq!(
                super::consume_authorization_code(&db, &code, now)
                    .await
                    .unwrap(),
                admissible
            );
            let stored = oauth_codes::Entity::find_by_id(code.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                stored.used_at.map(|at| at.with_timezone(&Utc)),
                admissible.then_some(now)
            );
            assert!(
                !super::consume_authorization_code(&db, &code, now)
                    .await
                    .unwrap()
            );
            if admissible {
                super::verify_consumed_authorization_code(&db, &code, now)
                    .await
                    .expect("exact code settlement");
                let mut changed: oauth_codes::ActiveModel = stored.into();
                changed.used_at = Set(None);
                changed.update(&db).await.expect("inject lost consumption");
                let error = super::verify_consumed_authorization_code(&db, &code, now)
                    .await
                    .expect_err("missing consumption marker must not settle");
                assert_eq!(error.error, "server_error");
            }
        }
    }

    #[test]
    fn oauth_settlement_timestamp_matches_database_precision() {
        let instant = chrono::DateTime::<Utc>::from_timestamp(1_800_000_000, 123_456_789)
            .unwrap()
            .fixed_offset();
        let postgres = super::oauth_persisted_timestamp(sea_orm::DbBackend::Postgres, instant)
            .expect("PostgreSQL precision");
        assert_eq!(postgres.timestamp_subsec_nanos(), 123_456_000);
        assert_eq!(
            super::oauth_persisted_timestamp(sea_orm::DbBackend::Sqlite, instant)
                .expect("SQLite precision"),
            instant
        );
    }

    #[test]
    fn authorization_code_cannot_adopt_a_newer_consent_epoch() {
        let now = Utc::now();
        let code = oauth_codes::Model {
            id: Uuid::new_v4(),
            app_id: Uuid::new_v4(),
            user_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            code_hash: "digest".to_string(),
            consent_id: None,
            redirect_uri: "https://example.com/callback".to_string(),
            scopes: serde_json::json!(["profile"]),
            code_challenge: "challenge".to_string(),
            code_challenge_method: "S256".to_string(),
            expires_at: (now + chrono::Duration::minutes(10)).into(),
            used_at: None,
            created_at: now.into(),
        };
        assert_eq!(
            code.scopes_list().expect("valid stored scopes"),
            vec!["profile".to_string()]
        );
        for malformed in [
            serde_json::json!(["profile", 42]),
            serde_json::json!(["profile", null]),
            serde_json::json!("profile"),
        ] {
            let mut damaged = code.clone();
            damaged.scopes = malformed;
            assert!(damaged.scopes_list().is_err());
        }
        let older = (now - chrono::Duration::seconds(1)).into();
        let newer = (now + chrono::Duration::seconds(1)).into();
        let id = Uuid::new_v4();
        let replacement = Uuid::new_v4();
        assert!(super::validate_code_consent_epoch(&code, None, None).is_ok());
        assert!(
            super::validate_code_consent_epoch(&code, Some(&older), Some(id)).is_err(),
            "legacy unbound code cannot adopt a consent"
        );
        let mut code = code;
        code.consent_id = Some(id);
        assert!(super::validate_code_consent_epoch(&code, Some(&older), Some(id)).is_ok());
        assert!(
            super::validate_code_consent_epoch(&code, Some(&code.created_at), Some(id)).is_ok()
        );
        assert!(
            super::validate_code_consent_epoch(&code, Some(&code.created_at), Some(replacement))
                .is_err(),
            "same-timestamp replacement is a different generation"
        );
        assert!(
            super::validate_code_consent_epoch(&code, None, None).is_err(),
            "a bound code cannot silently become consent-exempt"
        );
        let error = super::validate_code_consent_epoch(&code, Some(&newer), Some(id))
            .expect_err("a stale code cannot adopt later consent");
        assert_eq!(error.error, "invalid_grant");
    }

    #[tokio::test]
    async fn locked_consent_revalidation_rejects_stale_grant_epoch_and_scopes() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        db.execute_unprepared(
            "CREATE TABLE auth_application_clock (id INTEGER PRIMARY KEY, host_ms BIGINT NOT NULL, database_ms BIGINT NOT NULL)",
        )
        .await
        .expect("application clock table");
        db.execute_unprepared("INSERT INTO auth_application_clock VALUES (1, 0, 0)")
            .await
            .expect("application clock floor");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(tenants::Entity)))
            .await
            .expect("tenants table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_apps::Entity)))
            .await
            .expect("OAuth apps table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(users::Entity)))
            .await
            .expect("users table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_consents::Entity)))
            .await
            .expect("OAuth consents table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_tokens::Entity)))
            .await
            .expect("OAuth tokens table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_codes::Entity)))
            .await
            .expect("OAuth codes table");

        let tenant = tenants::ActiveModel::new("Consent lock tenant", "consent-lock")
            .insert(&db)
            .await
            .expect("tenant");
        let mut client = app(
            serde_json::json!(["profile", "email"]),
            serde_json::json!(["authorization_code", "refresh_token"]),
        );
        client.tenant_id = tenant.id;
        client.redirect_uris = serde_json::json!(["https://example.com/callback"]);
        let active_app: crate::models::_entities::oauth_apps::ActiveModel = client.clone().into();
        active_app.insert(&db).await.expect("OAuth app");
        let user = users::ActiveModel::new(
            tenant.id,
            "consent-lock@example.com",
            "unused-password-hash",
        )
        .insert(&db)
        .await
        .expect("OAuth subject");

        let granted_at: DateTimeWithTimeZone = Utc::now().into();
        let consent = oauth_consents::ActiveModel {
            id: Set(Uuid::new_v4()),
            app_id: Set(client.id),
            user_id: Set(user.id),
            tenant_id: Set(tenant.id),
            scopes: Set(serde_json::json!(["profile", "email"])),
            granted_at: Set(granted_at),
            revoked_at: Set(None),
        }
        .insert(&db)
        .await
        .expect("active consent");

        let now = Utc::now();
        let original_code = oauth_codes::ActiveModel {
            id: Set(Uuid::new_v4()),
            app_id: Set(client.id),
            user_id: Set(user.id),
            tenant_id: Set(tenant.id),
            code_hash: Set("consent-generation-code".into()),
            consent_id: Set(Some(consent.id)),
            redirect_uri: Set("https://example.com/callback".into()),
            scopes: Set(serde_json::json!(["profile"])),
            code_challenge: Set("challenge".into()),
            code_challenge_method: Set("S256".into()),
            expires_at: Set((now + chrono::Duration::minutes(10)).into()),
            used_at: Set(Some(now.into())),
            created_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .expect("consumed original code");
        let current_id = Uuid::new_v4();
        let current = oauth_tokens::ActiveModel {
            id: Set(current_id),
            app_id: Set(client.id),
            user_id: Set(Some(user.id)),
            tenant_id: Set(tenant.id),
            token_hash: Set("consent-bound-refresh-token".to_string()),
            family_id: Set(current_id),
            authorization_code_id: Set(Some(original_code.id)),
            grant_type: Set(super::AUTHORIZATION_CODE_GRANT.to_string()),
            token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
            consent_granted_at: Set(Some(granted_at)),
            scopes: Set(serde_json::json!(["profile"])),
            expires_at: Set((now + chrono::Duration::hours(1)).into()),
            revoked_at: Set(None),
            last_used_at: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .expect("current refresh token");
        let prepared = PreparedOAuthTokens {
            access_token: "access-after-consent-change".to_string(),
            access_model: oauth_tokens::ActiveModel {
                id: Set(Uuid::new_v4()),
                app_id: Set(client.id),
                user_id: Set(Some(user.id)),
                tenant_id: Set(tenant.id),
                token_hash: Set("access-after-consent-change".to_string()),
                family_id: Set(current_id),
                authorization_code_id: Set(Some(original_code.id)),
                grant_type: Set(super::AUTHORIZATION_CODE_GRANT.to_string()),
                token_kind: Set(oauth_tokens::TOKEN_KIND_ACCESS.to_string()),
                consent_granted_at: Set(Some(granted_at)),
                scopes: Set(serde_json::json!(["profile"])),
                expires_at: Set((now + chrono::Duration::minutes(15)).into()),
                revoked_at: Set(None),
                last_used_at: Set(None),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            },
            refresh_token: Some("replacement-after-consent-change".to_string()),
            refresh_model: Some(oauth_tokens::ActiveModel {
                id: Set(Uuid::new_v4()),
                app_id: Set(client.id),
                user_id: Set(Some(user.id)),
                tenant_id: Set(tenant.id),
                token_hash: Set("replacement-after-consent-change".to_string()),
                family_id: Set(current_id),
                authorization_code_id: Set(Some(original_code.id)),
                grant_type: Set(super::AUTHORIZATION_CODE_GRANT.to_string()),
                token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
                consent_granted_at: Set(Some(granted_at)),
                scopes: Set(serde_json::json!(["profile"])),
                expires_at: Set((now + chrono::Duration::hours(1)).into()),
                revoked_at: Set(None),
                last_used_at: Set(None),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }),
            consent_granted_at: Some(granted_at),
            expires_in: 900,
        };

        super::validate_token_consent_generation(&db, &current, Some(consent.id))
            .await
            .expect("original consumed code proves generation");
        super::validate_prepared_consent_lineage(&prepared, Some(original_code.id))
            .expect("prepared models retain exact code");
        assert!(super::validate_prepared_consent_lineage(&prepared, Some(Uuid::new_v4())).is_err());
        let mut unbound = current.clone();
        unbound.authorization_code_id = None;
        assert!(
            super::validate_token_consent_generation(&db, &unbound, Some(consent.id))
                .await
                .is_err()
        );
        // A successful token insert can still disturb the grant that admitted
        // it. Neither the one-use code nor the refresh credential may be lost.
        let mut unused = original_code.clone();
        unused.id = Uuid::new_v4();
        unused.code_hash = "unused-consent-bound-code".to_string();
        unused.used_at = None;
        let unused_row: oauth_codes::ActiveModel = unused.clone().into();
        unused_row.insert(&db).await.expect("unused code");
        let mut exchange_access = prepared.access_model.clone();
        let exchange_id = Uuid::new_v4();
        exchange_access.id = Set(exchange_id);
        exchange_access.family_id = Set(exchange_id);
        exchange_access.authorization_code_id = Set(Some(unused.id));
        let exchange = PreparedOAuthTokens {
            access_token: prepared.access_token.clone(),
            access_model: exchange_access,
            refresh_token: None,
            refresh_model: None,
            consent_granted_at: Some(granted_at),
            expires_in: 900,
        };
        db.execute_unprepared(
            "CREATE TRIGGER revoke_consent_on_token_write AFTER INSERT ON oauth_tokens
             WHEN NEW.token_kind = 'access'
             BEGIN UPDATE oauth_consents SET revoked_at = NEW.created_at
             WHERE app_id = NEW.app_id AND user_id = NEW.user_id AND tenant_id = NEW.tenant_id;
             END;",
        )
        .await
        .expect("inject a storage fault");
        for error in [
            super::commit_authorization_code_exchange(
                &db,
                &client,
                &unused,
                &exchange,
                false,
                &test_clock,
            )
            .await
            .expect_err("code exchange must roll back"),
            super::commit_refresh_rotation(
                &db,
                &client,
                &current,
                &prepared,
                false,
                false,
                &test_clock,
            )
            .await
            .expect_err("refresh must roll back"),
        ] {
            assert_eq!(error.error, "server_error");
            assert!(error.description.contains("subject or consent"));
        }
        let stored_code = oauth_codes::Entity::find_by_id(unused.id)
            .one(&db)
            .await
            .unwrap();
        assert!(stored_code.as_ref() == Some(&unused));
        assert_eq!(
            oauth_consents::Entity::find_by_id(consent.id)
                .one(&db)
                .await
                .unwrap(),
            Some(consent.clone())
        );
        assert_eq!(oauth_tokens::Entity::find().count(&db).await.unwrap(), 1);
        db.execute_unprepared("DROP TRIGGER revoke_consent_on_token_write")
            .await
            .expect("remove fault");

        let mut retired: oauth_consents::ActiveModel = consent.clone().into();
        retired.revoked_at = Set(Some(now.into()));
        retired.update(&db).await.expect("retire old grant");
        assert!(
            super::validate_token_consent_generation(&db, &current, Some(consent.id))
                .await
                .is_err(),
            "a stale grant observation cannot authorize a retired code"
        );
        let mut replacement: oauth_consents::ActiveModel = consent.clone().into();
        replacement.id = Set(Uuid::new_v4());
        replacement.revoked_at = Set(None);
        let changed_consent = replacement
            .insert(&db)
            .await
            .expect("same-timestamp replacement");
        let live_consent = super::validate_locked_oauth_consent(
            &db,
            &client,
            tenant.id,
            user.id,
            &["profile".to_string()],
            Some(granted_at),
        )
        .await
        .expect("timestamp alone cannot distinguish grants");
        let live_id = live_consent.map(|row| row.id);
        assert_eq!(live_id, Some(changed_consent.id));
        let stale_epoch = super::validate_token_consent_generation(&db, &current, live_id)
            .await
            .expect_err("different UUID must reject in-flight issuance");
        assert_eq!(stale_epoch.error, "invalid_grant");

        let commit_error = super::commit_refresh_rotation(
            &db,
            &client,
            &current,
            &prepared,
            false,
            false,
            &test_clock,
        )
        .await
        .expect_err("refresh commit must revalidate consent under app/subject locks");
        assert_eq!(commit_error.error, "invalid_grant");
        let unchanged = oauth_tokens::Entity::find_by_id(current.id)
            .one(&db)
            .await
            .expect("reload refresh token")
            .expect("refresh token remains present");
        assert!(
            unchanged.revoked_at.is_none(),
            "a consent-epoch mismatch must not consume the presented refresh token"
        );
        assert_eq!(
            oauth_tokens::Entity::find()
                .count(&db)
                .await
                .expect("count OAuth tokens"),
            1,
            "a rejected in-flight rotation must not persist replacement credentials"
        );

        let mut narrowed: oauth_consents::ActiveModel = changed_consent.into();
        narrowed.scopes = Set(serde_json::json!(["profile"]));
        let narrowed = narrowed.update(&db).await.expect("narrow consent");
        let widened_token = super::validate_locked_oauth_consent(
            &db,
            &client,
            tenant.id,
            user.id,
            &["profile".to_string(), "email".to_string()],
            Some(narrowed.granted_at),
        )
        .await
        .expect_err("token scopes must still be covered by current consent");
        assert_eq!(widened_token.error, "invalid_scope");

        let epoch = narrowed.granted_at;
        let mut malformed: oauth_consents::ActiveModel = narrowed.into();
        malformed.scopes = Set(serde_json::json!(["profile", 42]));
        let malformed = malformed
            .update(&db)
            .await
            .expect("persist malformed consent");
        assert!(malformed.scopes_list().is_err());

        let error = super::validate_locked_oauth_consent(
            &db,
            &client,
            tenant.id,
            user.id,
            &["profile".to_string()],
            Some(epoch),
        )
        .await
        .expect_err("partially malformed consent must not authorize token issuance");
        assert_eq!(error.error, "invalid_grant");
    }

    #[tokio::test]
    async fn inactive_tenant_after_code_preflight_still_revokes_replayed_lineage() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        db.execute_unprepared(
            "CREATE TABLE auth_application_clock (id INTEGER PRIMARY KEY, host_ms BIGINT NOT NULL, database_ms BIGINT NOT NULL)",
        )
        .await
        .expect("application clock table");
        db.execute_unprepared("INSERT INTO auth_application_clock VALUES (1, 0, 0)")
            .await
            .expect("application clock floor");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(tenants::Entity)))
            .await
            .expect("tenants table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_apps::Entity)))
            .await
            .expect("oauth_apps table");
        db.execute_unprepared(
            r#"CREATE TABLE oauth_tokens (
                id TEXT PRIMARY KEY NOT NULL,
                app_id TEXT NOT NULL,
                user_id TEXT NULL,
                tenant_id TEXT NOT NULL,
                token_hash TEXT NOT NULL,
                family_id TEXT NOT NULL,
                authorization_code_id TEXT NULL,
                grant_type TEXT NOT NULL,
                scopes TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                revoked_at TEXT NULL,
                last_used_at TEXT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                token_kind TEXT NOT NULL DEFAULT 'refresh',
                consent_granted_at TEXT NULL
            )"#,
        )
        .await
        .expect("oauth_tokens table");
        db.execute_unprepared(
            r#"CREATE TABLE oauth_authorization_codes (
                id TEXT PRIMARY KEY NOT NULL,
                app_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                tenant_id TEXT NOT NULL,
                code_hash TEXT NOT NULL,
                consent_id TEXT NULL,
                redirect_uri TEXT NOT NULL,
                scopes TEXT NOT NULL,
                code_challenge TEXT NOT NULL,
                code_challenge_method TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                used_at TEXT NULL,
                created_at TEXT NOT NULL
            )"#,
        )
        .await
        .expect("oauth_authorization_codes table");

        let tenant_id = Uuid::new_v4();
        let app_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let mut tenant =
            tenants::ActiveModel::new("Inactive replay tenant", "inactive-replay-tenant");
        tenant.id = Set(tenant_id);
        tenant.is_active = Set(false);
        tenant.insert(&db).await.expect("inactive tenant");

        let mut client = app(
            serde_json::json!(["openid"]),
            serde_json::json!(["authorization_code", "refresh_token"]),
        );
        client.id = app_id;
        client.tenant_id = tenant_id;
        let active_app: crate::models::_entities::oauth_apps::ActiveModel = client.clone().into();
        active_app.insert(&db).await.expect("OAuth app");

        let now = Utc::now();
        let make_code = |id, used_at| oauth_codes::Model {
            id,
            app_id,
            user_id,
            tenant_id,
            code_hash: format!("code-{id}"),
            consent_id: None,
            redirect_uri: "https://client.example/callback".to_string(),
            scopes: serde_json::json!(["openid"]),
            code_challenge: "challenge".to_string(),
            code_challenge_method: "S256".to_string(),
            expires_at: (now + chrono::Duration::minutes(5)).into(),
            used_at,
            created_at: now.into(),
        };
        let replayed_snapshot = make_code(Uuid::new_v4(), None);
        let mut replayed_row: oauth_codes::ActiveModel = replayed_snapshot.clone().into();
        replayed_row.used_at = Set(Some(now.into()));
        replayed_row
            .insert(&db)
            .await
            .expect("insert concurrently consumed code");

        let unused_snapshot = make_code(Uuid::new_v4(), None);
        let unused_row: oauth_codes::ActiveModel = unused_snapshot.clone().into();
        unused_row.insert(&db).await.expect("insert unused code");

        let make_token = |id, code_id, family_id, kind: &str| oauth_tokens::ActiveModel {
            id: Set(id),
            app_id: Set(app_id),
            user_id: Set(Some(user_id)),
            tenant_id: Set(tenant_id),
            token_hash: Set(format!("token-{id}")),
            family_id: Set(family_id),
            authorization_code_id: Set(Some(code_id)),
            grant_type: Set("authorization_code".to_string()),
            token_kind: Set(kind.to_string()),
            consent_granted_at: Set(None),
            scopes: Set(serde_json::json!(["openid"])),
            expires_at: Set((now + chrono::Duration::days(1)).into()),
            revoked_at: Set(None),
            last_used_at: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        };
        let replayed_family = Uuid::new_v4();
        let replayed_access_id = Uuid::new_v4();
        let replayed_refresh_id = Uuid::new_v4();
        make_token(
            replayed_access_id,
            replayed_snapshot.id,
            replayed_family,
            "access",
        )
        .insert(&db)
        .await
        .expect("replayed access row");
        make_token(
            replayed_refresh_id,
            replayed_snapshot.id,
            replayed_family,
            "refresh",
        )
        .insert(&db)
        .await
        .expect("replayed refresh row");

        let unused_family = Uuid::new_v4();
        let unused_token_id = Uuid::new_v4();
        make_token(unused_token_id, unused_snapshot.id, unused_family, "access")
            .insert(&db)
            .await
            .expect("unused code access row");

        let prepared = PreparedOAuthTokens {
            access_token: "not-published".to_string(),
            access_model: make_token(
                Uuid::new_v4(),
                replayed_snapshot.id,
                replayed_family,
                "access",
            ),
            refresh_token: None,
            refresh_model: None,
            consent_granted_at: None,
            expires_in: 1,
        };
        let replay_error = super::commit_authorization_code_exchange(
            &db,
            &client,
            &replayed_snapshot,
            &prepared,
            false,
            &test_clock,
        )
        .await
        .expect_err(
            "a concurrent code replay must revoke its lineage even after tenant deactivation",
        );
        assert_eq!(replay_error.error, "invalid_grant");
        for id in [replayed_access_id, replayed_refresh_id] {
            assert!(
                oauth_tokens::Entity::find_by_id(id)
                    .one(&db)
                    .await
                    .expect("lookup")
                    .expect("token")
                    .revoked_at
                    .is_some(),
                "every token issued from the replayed code must be revoked"
            );
        }

        let unused_error = super::commit_authorization_code_exchange(
            &db,
            &client,
            &unused_snapshot,
            &prepared,
            false,
            &test_clock,
        )
        .await
        .expect_err("an unused code must remain an inactive-client rejection");
        assert_eq!(unused_error.error, "invalid_client");
        assert!(
            oauth_tokens::Entity::find_by_id(unused_token_id)
                .one(&db)
                .await
                .expect("lookup")
                .expect("token")
                .revoked_at
                .is_none(),
            "an unused code must not revoke its token lineage"
        );
    }

    #[tokio::test]
    async fn inactive_tenant_after_refresh_preflight_preserves_admitted_proof_and_revokes_unproved_replay()
     {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(tenants::Entity)))
            .await
            .expect("tenants table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_apps::Entity)))
            .await
            .expect("oauth_apps table");
        db.execute_unprepared(
            r#"CREATE TABLE oauth_tokens (
                id TEXT PRIMARY KEY NOT NULL,
                app_id TEXT NOT NULL,
                user_id TEXT NULL,
                tenant_id TEXT NOT NULL,
                token_hash TEXT NOT NULL,
                family_id TEXT NOT NULL,
                authorization_code_id TEXT NULL,
                grant_type TEXT NOT NULL,
                scopes TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                revoked_at TEXT NULL,
                last_used_at TEXT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                token_kind TEXT NOT NULL DEFAULT 'refresh',
                consent_granted_at TEXT NULL
            )"#,
        )
        .await
        .expect("oauth_tokens table");

        let tenant_id = Uuid::new_v4();
        let app_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let mut tenant =
            tenants::ActiveModel::new("Inactive refresh tenant", "inactive-refresh-tenant");
        tenant.id = Set(tenant_id);
        tenant.is_active = Set(false);
        tenant.insert(&db).await.expect("inactive tenant");

        let mut client = app(
            serde_json::json!(["openid"]),
            serde_json::json!(["authorization_code", "refresh_token"]),
        );
        client.id = app_id;
        client.tenant_id = tenant_id;
        let active_app: crate::models::_entities::oauth_apps::ActiveModel = client.clone().into();
        active_app.insert(&db).await.expect("OAuth app");

        let now = Utc::now();
        let family_id = Uuid::new_v4();
        let stale_hash = "stale-refresh-hash";
        let make_token = |id, hash: &str, revoked_at, last_used_at| oauth_tokens::ActiveModel {
            id: Set(id),
            app_id: Set(app_id),
            user_id: Set(Some(user_id)),
            tenant_id: Set(tenant_id),
            token_hash: Set(hash.to_string()),
            family_id: Set(family_id),
            authorization_code_id: Set(None),
            grant_type: Set("authorization_code".to_string()),
            token_kind: Set("refresh".to_string()),
            consent_granted_at: Set(None),
            scopes: Set(serde_json::json!(["openid"])),
            expires_at: Set((now + chrono::Duration::days(1)).into()),
            revoked_at: Set(revoked_at),
            last_used_at: Set(last_used_at),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        };
        let mut predecessor = make_token(family_id, stale_hash, None, None);
        predecessor.created_at = Set((now - chrono::Duration::minutes(3)).into());
        let current = predecessor
            .insert(&db)
            .await
            .expect("preflight refresh snapshot");
        let rotated_at = now - chrono::Duration::minutes(2);
        let mut stored_stale: oauth_tokens::ActiveModel = current.clone().into();
        stored_stale.revoked_at = Set(Some(rotated_at.into()));
        stored_stale.last_used_at = Set(Some(rotated_at.into()));
        stored_stale.updated_at = Set(rotated_at.into());
        let stored_stale = stored_stale
            .update(&db)
            .await
            .expect("simulate concurrent rotation");
        assert!(super::within_refresh_rotation_grace(
            &stored_stale,
            rotated_at
        ));
        assert!(!super::within_refresh_rotation_grace(&stored_stale, now));

        let live_id = Uuid::new_v4();
        make_token(live_id, "live-successor", None, None)
            .insert(&db)
            .await
            .expect("live family descendant");

        let prepared = PreparedOAuthTokens {
            access_token: "not-published".to_string(),
            access_model: make_token(Uuid::new_v4(), "prepared-access", None, None),
            refresh_token: None,
            refresh_model: None,
            consent_granted_at: None,
            expires_in: 1,
        };
        // Both admitted proof-bearing cases (a live predecessor and a
        // predecessor observed in grace) may outlast grace before the
        // tenant fence is acquired. Neither may revoke the live successor.
        for admitted in [&current, &stored_stale] {
            let error = super::commit_refresh_rotation(
                &db,
                &client,
                admitted,
                &prepared,
                false,
                true,
                &test_clock,
            )
            .await
            .expect_err("tenant deactivation must deny proof-bearing issuance");
            assert_eq!(error.error, "invalid_client");
            assert!(
                oauth_tokens::Entity::find_by_id(live_id)
                    .one(&db)
                    .await
                    .unwrap()
                    .unwrap()
                    .revoked_at
                    .is_none(),
                "an admitted proof-bearing request must not become replay evidence"
            );
            assert_eq!(oauth_tokens::Entity::find().count(&db).await.unwrap(), 2);
        }

        let error = super::commit_refresh_rotation(
            &db,
            &client,
            &current,
            &prepared,
            false,
            false,
            &test_clock,
        )
        .await
        .expect_err(
            "an unproved refresh replay must revoke its family even after tenant deactivation",
        );
        assert_eq!(error.error, "invalid_grant");
        assert!(
            oauth_tokens::Entity::find_by_id(live_id)
                .one(&db)
                .await
                .expect("lookup")
                .expect("live descendant")
                .revoked_at
                .is_some(),
            "a replayed refresh must revoke every live family descendant"
        );
    }

    #[tokio::test]
    async fn refresh_reuse_revocation_failure_is_reported_and_can_be_retried() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(tenants::Entity)))
            .await
            .expect("tenants table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_apps::Entity)))
            .await
            .expect("oauth_apps table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_tokens::Entity)))
            .await
            .expect("oauth_tokens table");

        let app_id = Uuid::new_v4();
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let family_id = Uuid::new_v4();
        let now = Utc::now();
        let raw_stale_token = "revoked-refresh-cookie";
        let stale_hash = crate::auth::hash_refresh_token(raw_stale_token);
        let mut client = app(
            serde_json::json!(["openid"]),
            serde_json::json!(["authorization_code", "refresh_token"]),
        );
        client.id = app_id;
        client.tenant_id = tenant_id;
        let mut tenant = tenants::ActiveModel::new("Replay test tenant", "replay-test-tenant");
        tenant.id = Set(tenant_id);
        tenant.insert(&db).await.expect("insert tenant");
        let active_app: crate::models::_entities::oauth_apps::ActiveModel = client.clone().into();
        active_app.insert(&db).await.expect("insert OAuth app");

        let make_token = |id, hash: &str, revoked_at| oauth_tokens::ActiveModel {
            id: Set(id),
            app_id: Set(app_id),
            user_id: Set(Some(user_id)),
            tenant_id: Set(tenant_id),
            token_hash: Set(hash.to_string()),
            family_id: Set(family_id),
            authorization_code_id: Set(None),
            grant_type: Set(super::AUTHORIZATION_CODE_GRANT.to_string()),
            token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
            consent_granted_at: Set(None),
            scopes: Set(serde_json::json!(["openid"])),
            expires_at: Set((now + chrono::Duration::days(1)).into()),
            revoked_at: Set(revoked_at),
            last_used_at: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        };
        make_token(
            family_id,
            &stale_hash,
            Some((now - chrono::Duration::minutes(2)).into()),
        )
        .insert(&db)
        .await
        .expect("insert revoked root");
        let live_id = Uuid::new_v4();
        make_token(live_id, "live-hash", None)
            .insert(&db)
            .await
            .expect("insert live descendant");

        // Even a corrupt shared family id cannot revoke another subject's
        // credentials within the same app and tenant.
        let unrelated_id = Uuid::new_v4();
        let mut unrelated = make_token(unrelated_id, "other-subject-hash", None);
        unrelated.user_id = Set(Some(Uuid::new_v4()));
        unrelated
            .insert(&db)
            .await
            .expect("insert unrelated subject");

        let mut stale_client = client.clone();
        stale_client.client_secret_hash = Some("superseded-hash".to_string());
        let error = super::validate_refresh_token(
            &db,
            &stale_client,
            tenant_id,
            raw_stale_token,
            false,
            &test_clock,
        )
        .await
        .expect_err("stale client cannot authorize refresh replay revocation");
        assert_eq!(error.error, "invalid_client");
        assert!(
            oauth_tokens::Entity::find_by_id(live_id)
                .one(&db)
                .await
                .expect("lookup")
                .expect("descendant")
                .revoked_at
                .is_none()
        );

        db.execute_unprepared(
            "CREATE TRIGGER fail_refresh_reuse_revocation BEFORE UPDATE ON oauth_tokens
             BEGIN SELECT RAISE(FAIL, 'simulated persistence failure'); END;",
        )
        .await
        .expect("create fault injection");

        let error = super::validate_refresh_token(
            &db,
            &client,
            tenant_id,
            raw_stale_token,
            false,
            &test_clock,
        )
        .await
        .expect_err("real token validation must surface revocation failure");
        assert_eq!(error.error, "server_error");
        assert!(
            oauth_tokens::Entity::find_by_id(live_id)
                .one(&db)
                .await
                .expect("lookup")
                .expect("live token")
                .revoked_at
                .is_none()
        );

        db.execute_unprepared("DROP TRIGGER fail_refresh_reuse_revocation")
            .await
            .expect("remove fault injection");
        // A newly presented stale bearer still triggers revocation even
        // when a retry proof is supplied; admission is not granted by the
        // presence of the header alone.
        let retry = super::validate_refresh_token(
            &db,
            &client,
            tenant_id,
            raw_stale_token,
            true,
            &test_clock,
        )
        .await
        .expect_err("a new proof-bearing replay must not bypass revocation");
        assert_eq!(retry.error, "invalid_grant");
        assert!(
            oauth_tokens::Entity::find_by_id(live_id)
                .one(&db)
                .await
                .expect("lookup")
                .expect("descendant")
                .revoked_at
                .is_some()
        );
        assert!(
            oauth_tokens::Entity::find_by_id(unrelated_id)
                .one(&db)
                .await
                .expect("lookup")
                .expect("unrelated subject")
                .revoked_at
                .is_none()
        );
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_bulk_oauth_revocation_prelocks_exact_rows_without_waiting() {
        let db =
            sea_orm::Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
                .await
                .unwrap();
        let schema = format!("oauth_bulk_fence_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let tenant = uuid::Uuid::new_v4();
        let app = uuid::Uuid::new_v4();
        let user = uuid::Uuid::new_v4();
        let other = uuid::Uuid::new_v4();
        let token = uuid::Uuid::new_v4();
        let code = uuid::Uuid::new_v4();
        let unrelated = uuid::Uuid::new_v4();
        let consent = uuid::Uuid::new_v4();
        let other_app_token = uuid::Uuid::new_v4();
        let other_app = uuid::Uuid::new_v4();
        let setup = db.begin().await.unwrap();
        setup
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        setup.execute_unprepared(&format!(
            "CREATE TABLE oauth_tokens (id UUID PRIMARY KEY, tenant_id UUID, app_id UUID, user_id UUID, grant_type TEXT, revoked_at TIMESTAMPTZ, updated_at TIMESTAMPTZ);
             CREATE TABLE oauth_authorization_codes (id UUID PRIMARY KEY, tenant_id UUID, app_id UUID, user_id UUID, used_at TIMESTAMPTZ);
             CREATE TABLE oauth_consents (id UUID PRIMARY KEY, tenant_id UUID, app_id UUID, user_id UUID, revoked_at TIMESTAMPTZ);
             INSERT INTO oauth_tokens VALUES ('{token}', '{tenant}', '{app}', '{user}', 'authorization_code', NULL, NULL),
                 ('{unrelated}', '{tenant}', '{app}', '{other}', 'authorization_code', NULL, NULL),
                 ('{other_app_token}', '{tenant}', '{other_app}', '{user}', 'authorization_code', NULL, NULL);
             INSERT INTO oauth_authorization_codes VALUES ('{code}', '{tenant}', '{app}', '{user}', NULL);
             INSERT INTO oauth_consents VALUES ('{consent}', '{tenant}', '{app}', '{user}', NULL);"
        )).await.unwrap();
        setup.commit().await.unwrap();

        // A nonprivileged owner subject to FORCE RLS must not commit a
        // partial revocation, even if an earlier relation was visible.
        for (table, id) in [
            ("oauth_tokens", token),
            ("oauth_authorization_codes", code),
            ("oauth_consents", consent),
        ] {
            let policy = db.begin().await.unwrap();
            policy
                .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            policy
                .execute_unprepared(&format!(
                    "ALTER TABLE {table} ENABLE ROW LEVEL SECURITY;
                 ALTER TABLE {table} FORCE ROW LEVEL SECURITY;
                 CREATE POLICY hidden_credential ON {table} USING (id <> '{id}')"
                ))
                .await
                .unwrap();
            let active = policy
                .query_one_raw(sea_orm::Statement::from_string(
                    sea_orm::DbBackend::Postgres,
                    format!("SELECT row_security_active('{table}'::regclass) AS active"),
                ))
                .await
                .unwrap()
                .unwrap()
                .try_get::<bool>("", "active")
                .unwrap();
            policy.commit().await.unwrap();
            if active {
                let writer = db.begin().await.unwrap();
                writer
                    .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                    .await
                    .unwrap();
                assert!(
                    super::lock_bulk_oauth_credentials(
                        &writer,
                        tenant,
                        super::BulkOAuthRevocationScope::Application(app),
                    )
                    .await
                    .is_err(),
                    "{table}"
                );
                writer.rollback().await.unwrap();
                if table != "oauth_consents" {
                    let writer = db.begin().await.unwrap();
                    writer
                        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                        .await
                        .unwrap();
                    assert!(
                        super::revoke_user_delegated_tokens_in_tx(
                            &writer,
                            tenant,
                            user,
                            chrono::Utc::now(),
                        )
                        .await
                        .is_err(),
                        "{table}"
                    );
                    writer.rollback().await.unwrap();
                }
            }
            db.execute_unprepared(&format!(
                "ALTER TABLE {schema}.{table} DISABLE ROW LEVEL SECURITY;
                 DROP POLICY hidden_credential ON {schema}.{table}"
            ))
            .await
            .unwrap();
        }

        for (table, id) in [
            ("oauth_tokens", token),
            ("oauth_authorization_codes", code),
            ("oauth_consents", consent),
        ] {
            for lock in [
                format!("SELECT id FROM {table} WHERE id = '{id}' FOR UPDATE"),
                format!("LOCK TABLE {table} IN SHARE MODE"),
            ] {
                let owner = db.begin().await.unwrap();
                owner
                    .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                    .await
                    .unwrap();
                owner.execute_unprepared(&lock).await.unwrap();
                let mut scopes = vec![
                    super::BulkOAuthRevocationScope::Application(app),
                    super::BulkOAuthRevocationScope::Consent {
                        app_id: app,
                        user_id: user,
                    },
                ];
                if table != "oauth_consents" {
                    scopes.push(super::BulkOAuthRevocationScope::User(user));
                }
                for scope in scopes {
                    let writer = db.begin().await.unwrap();
                    writer
                        .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                        .await
                        .unwrap();
                    let result = tokio::time::timeout(
                        std::time::Duration::from_secs(3),
                        super::lock_bulk_oauth_credentials(&writer, tenant, scope),
                    )
                    .await
                    .expect("bulk prelock must not wait");
                    let error = result.unwrap_err();
                    assert_eq!(
                    rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                        sea_orm::DbBackend::Postgres, &error
                    ),
                    Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable)
                );
                    assert!(
                        rustok_core::resilience::retry::rollback_for_transaction_retry(
                            writer, &error, 1
                        )
                        .await
                        .unwrap()
                    );
                }
                // Exercise the real re-grant writer, not only its prelock helper.
                // The deliberately minimal fixture is sufficient because no
                // INSERT or credential UPDATE may be reached under contention.
                let writer = db.begin().await.unwrap();
                writer
                    .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                    .await
                    .unwrap();
                let scopes = serde_json::json!(["profile"]);
                let result = tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    crate::services::oauth_app::OAuthAppService::grant_consent_in_transaction(
                        &writer,
                        app,
                        user,
                        tenant,
                        &scopes,
                        Utc::now(),
                    ),
                )
                .await
                .expect("consent re-grant must not wait on a late credential lock");
                let error = match result {
                    Err(crate::services::oauth_app::GrantConsentAttempt::Fatal(
                        crate::error::Error::Database(error),
                    )) => error,
                    _ => panic!("consent re-grant must preserve the typed lock conflict"),
                };
                assert_eq!(
                rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                    sea_orm::DbBackend::Postgres, &error,
                ),
                Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
            );
                writer.rollback().await.unwrap();
                owner.rollback().await.unwrap();
            }
        }

        // No failed re-grant may leave a committed partial invalidation.
        let check = db.begin().await.unwrap();
        check
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        for (table, column, id) in [
            ("oauth_tokens", "revoked_at", token),
            ("oauth_authorization_codes", "used_at", code),
            ("oauth_consents", "revoked_at", consent),
        ] {
            let row = check
                .query_one_raw(sea_orm::Statement::from_string(
                    sea_orm::DbBackend::Postgres,
                    format!("SELECT {column} IS NULL AS unchanged FROM {table} WHERE id = '{id}'"),
                ))
                .await
                .unwrap()
                .unwrap();
            assert!(row.try_get::<bool>("", "unchanged").unwrap());
        }
        check.rollback().await.unwrap();

        let owner = db.begin().await.unwrap();
        owner
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        owner
            .execute_unprepared(&format!(
                "SELECT id FROM oauth_tokens WHERE id = '{unrelated}' FOR UPDATE"
            ))
            .await
            .unwrap();
        let writer = db.begin().await.unwrap();
        writer
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        // Consent scope must not lock either another user in this app or
        // another app for the same user. Roll back the probe before exercising
        // the broader user-wide writer.
        owner
            .execute_unprepared(&format!(
                "SELECT id FROM oauth_tokens WHERE id = '{other_app_token}' FOR UPDATE"
            ))
            .await
            .unwrap();
        super::lock_bulk_oauth_credentials(
            &writer,
            tenant,
            super::BulkOAuthRevocationScope::Consent {
                app_id: app,
                user_id: user,
            },
        )
        .await
        .unwrap();
        writer.rollback().await.unwrap();
        owner.rollback().await.unwrap();

        let writer = db.begin().await.unwrap();
        writer
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        let now = chrono::Utc::now();
        assert_eq!(
            super::revoke_user_delegated_tokens_in_tx(&writer, tenant, user, now)
                .await
                .unwrap(),
            2
        );
        writer.commit().await.unwrap();
        let check = db.begin().await.unwrap();
        check
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert_eq!(
            super::revoke_user_delegated_tokens_in_tx(&check, tenant, user, now)
                .await
                .unwrap(),
            0
        );
        check.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn exact_oauth_revocation_rejects_incomplete_settlement() {
        use sea_orm::QuerySelect;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        let family = Uuid::new_v4();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let unrelated = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "CREATE TABLE oauth_tokens (
                id TEXT PRIMARY KEY NOT NULL, family_id TEXT NOT NULL,
                revoked_at TEXT, updated_at TEXT);
             INSERT INTO oauth_tokens VALUES
                ('{first}', '{family}', NULL, NULL),
                ('{second}', '{family}', NULL, NULL),
                ('{unrelated}', '{unrelated}', NULL, NULL);"
        ))
        .await
        .unwrap();
        let scope = || sea_orm::Condition::all().add(oauth_tokens::Column::FamilyId.eq(family));
        let now = chrono::DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap();
        for (timing, effect) in [
            ("BEFORE", "SELECT RAISE(IGNORE)".to_string()),
            (
                "AFTER",
                format!("UPDATE oauth_tokens SET revoked_at = NULL WHERE id = '{second}'"),
            ),
            (
                "AFTER",
                format!("UPDATE oauth_tokens SET updated_at = NULL WHERE id = '{second}'"),
            ),
            (
                "AFTER",
                format!("DELETE FROM oauth_tokens WHERE id = '{second}'"),
            ),
        ] {
            db.execute_unprepared(&format!(
                "CREATE TRIGGER alter_revocation {timing} UPDATE OF revoked_at ON oauth_tokens
                 WHEN OLD.id = '{second}' AND OLD.revoked_at IS NULL
                 BEGIN {effect}; END;"
            ))
            .await
            .unwrap();
            let tx = db.begin().await.unwrap();
            tx.execute_unprepared("UPDATE oauth_tokens SET updated_at = updated_at WHERE 0")
                .await
                .unwrap();
            let error = super::revoke_oauth_token_scope_in_tx(&tx, scope(), now)
                .await
                .expect_err("incomplete revocation must fail");
            assert!(error.to_string().contains("did not settle"));
            tx.rollback().await.unwrap();
            let remaining = oauth_tokens::Entity::find()
                .select_only()
                .column(oauth_tokens::Column::Id)
                .filter(oauth_tokens::Column::RevokedAt.is_null())
                .into_tuple::<Uuid>()
                .all(&db)
                .await
                .unwrap();
            assert_eq!(remaining.len(), 3);
            assert!(remaining.contains(&first));
            assert!(remaining.contains(&second));
            assert!(remaining.contains(&unrelated));
            db.execute_unprepared("DROP TRIGGER alter_revocation")
                .await
                .unwrap();
        }
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared("UPDATE oauth_tokens SET updated_at = updated_at WHERE 0")
            .await
            .unwrap();
        assert_eq!(
            super::revoke_oauth_token_scope_in_tx(&tx, scope(), now)
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            super::revoke_oauth_token_scope_in_tx(&tx, scope(), now + chrono::Duration::seconds(1))
                .await
                .unwrap(),
            0
        );
        tx.commit().await.unwrap();
        let remaining = oauth_tokens::Entity::find()
            .select_only()
            .column(oauth_tokens::Column::Id)
            .filter(oauth_tokens::Column::RevokedAt.is_null())
            .into_tuple::<Uuid>()
            .all(&db)
            .await
            .unwrap();
        assert_eq!(remaining, vec![unrelated]);
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_exact_oauth_family_revocation_rejects_busy_scope_only() {
        use sea_orm::{Condition, DbBackend, Statement};
        use std::time::Duration;

        let db = Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("oauth_exact_revoke_{}", Uuid::new_v4().simple());
        let family = Uuid::new_v4();
        let target = Uuid::new_v4();
        let other = Uuid::new_v4();
        let tenant = Uuid::new_v4();
        let app = Uuid::new_v4();
        let subject = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema};
             CREATE TABLE {schema}.oauth_tokens (
                id UUID PRIMARY KEY, tenant_id UUID, app_id UUID, user_id UUID,
                family_id UUID, revoked_at TIMESTAMPTZ, updated_at TIMESTAMPTZ);
             INSERT INTO {schema}.oauth_tokens VALUES
                ('{target}', '{tenant}', '{app}', '{subject}', '{family}', NULL, NULL),
                ('{other}', '{tenant}', '{app}', '{subject}', '{other}', NULL, NULL)"
        ))
        .await
        .unwrap();
        let scope = || {
            Condition::all()
                .add(oauth_tokens::Column::TenantId.eq(tenant))
                .add(oauth_tokens::Column::AppId.eq(app))
                .add(oauth_tokens::Column::UserId.eq(subject))
                .add(oauth_tokens::Column::FamilyId.eq(family))
        };

        db.execute_unprepared(&format!(
            "ALTER TABLE {schema}.oauth_tokens ENABLE ROW LEVEL SECURITY;
             ALTER TABLE {schema}.oauth_tokens FORCE ROW LEVEL SECURITY;
             CREATE POLICY hidden_family ON {schema}.oauth_tokens USING (id <> '{target}')"
        ))
        .await
        .unwrap();
        let active = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                format!("SELECT row_security_active('{schema}.oauth_tokens'::regclass) AS active"),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<bool>("", "active")
            .unwrap();
        if active {
            let writer = db.begin().await.unwrap();
            writer
                .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            assert!(
                super::revoke_oauth_token_scope_in_tx(&writer, scope(), Utc::now())
                    .await
                    .is_err()
            );
            writer.rollback().await.unwrap();
        }
        db.execute_unprepared(&format!(
            "ALTER TABLE {schema}.oauth_tokens DISABLE ROW LEVEL SECURITY;
             DROP POLICY hidden_family ON {schema}.oauth_tokens"
        ))
        .await
        .unwrap();

        for lock in [
            format!("SELECT id FROM {schema}.oauth_tokens WHERE id = '{target}' FOR UPDATE"),
            format!("LOCK TABLE {schema}.oauth_tokens IN SHARE MODE"),
        ] {
            let holder = db.begin().await.unwrap();
            holder.execute_unprepared(&lock).await.unwrap();
            let tx = db.begin().await.unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            let error = tokio::time::timeout(
                Duration::from_secs(3),
                super::revoke_oauth_token_scope_in_tx(&tx, scope(), Utc::now()),
            )
            .await
            .expect("exact revocation must not wait")
            .unwrap_err();
            assert_eq!(
                rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                    DbBackend::Postgres,
                    &error,
                ),
                Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable),
            );
            tx.rollback().await.unwrap();
            holder.rollback().await.unwrap();
        }

        let holder = db.begin().await.unwrap();
        holder
            .execute_unprepared(&format!(
                "SELECT id FROM {schema}.oauth_tokens WHERE id = '{other}' FOR UPDATE"
            ))
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert_eq!(
            super::revoke_oauth_token_scope_in_tx(&tx, scope(), Utc::now())
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            super::revoke_oauth_token_scope_in_tx(&tx, scope(), Utc::now())
                .await
                .unwrap(),
            0
        );
        tx.commit().await.unwrap();
        holder.rollback().await.unwrap();

        let row = db.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!("SELECT COUNT(*) AS remaining FROM {schema}.oauth_tokens WHERE revoked_at IS NULL"),
        )).await.unwrap().unwrap();
        assert_eq!(row.try_get::<i64>("", "remaining").unwrap(), 1);
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn role_grant_change_retires_only_member_delegation_and_fails_closed() {
        use sea_orm::{DbBackend, Statement};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE auth_application_clock (id INTEGER, host_ms INTEGER, database_ms INTEGER);
             INSERT INTO auth_application_clock VALUES (1, 0, 0);
             CREATE TABLE roles (id BLOB, tenant_id BLOB);
             CREATE TABLE users (id BLOB, tenant_id BLOB);
             CREATE TABLE user_roles (role_id BLOB, user_id BLOB);
             CREATE TABLE oauth_tokens (
                id INTEGER, user_id BLOB, tenant_id BLOB, grant_type TEXT, revoked_at TEXT, updated_at TEXT
             );
             CREATE TABLE oauth_authorization_codes (
                id INTEGER, user_id BLOB, tenant_id BLOB, used_at TEXT
             );",
        )
        .await
        .unwrap();
        let tenant = Uuid::new_v4();
        let role = Uuid::new_v4();
        let member = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let outsider = Uuid::new_v4();
        let exec = |sql: &str, values: Vec<sea_orm::Value>| {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                sql,
                values,
            ))
        };
        exec(
            "INSERT INTO roles VALUES (?1, ?2)",
            vec![role.into(), tenant.into()],
        )
        .await
        .unwrap();
        exec(
            "INSERT INTO users VALUES (?1, ?2), (?3, ?4)",
            vec![
                member.into(),
                tenant.into(),
                outsider.into(),
                other_tenant.into(),
            ],
        )
        .await
        .unwrap();
        // Include a malformed cross-tenant relation. The revoker must never
        // use it as authority to modify the other tenant's credentials.
        exec(
            "INSERT INTO user_roles VALUES (?1, ?2), (?1, ?3)",
            vec![role.into(), member.into(), outsider.into()],
        )
        .await
        .unwrap();
        exec(
            "INSERT INTO oauth_tokens VALUES
             (1, ?1, ?2, 'authorization_code', NULL, NULL),
             (2, ?1, ?2, 'authorization_code', NULL, NULL),
             (3, NULL, ?2, 'client_credentials', NULL, NULL),
             (4, ?3, ?4, 'authorization_code', NULL, NULL)",
            vec![
                member.into(),
                tenant.into(),
                outsider.into(),
                other_tenant.into(),
            ],
        )
        .await
        .unwrap();
        exec(
            "INSERT INTO oauth_authorization_codes VALUES (1, ?1, ?2, NULL), (2, ?3, ?4, NULL)",
            vec![
                member.into(),
                tenant.into(),
                outsider.into(),
                other_tenant.into(),
            ],
        )
        .await
        .unwrap();

        db.execute_unprepared(
            "CREATE TRIGGER suppress_code_revocation
             BEFORE UPDATE OF used_at ON oauth_authorization_codes
             BEGIN SELECT RAISE(IGNORE); END;",
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        assert!(
            super::revoke_role_delegated_credentials_in_tx(&tx, tenant, role)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        let remaining_ids = |sql: &'static str| {
            let db = &db;
            async move {
                db.query_all_raw(Statement::from_string(DbBackend::Sqlite, sql.to_string()))
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|row| row.try_get::<i32>("", "id").unwrap())
                    .collect::<Vec<_>>()
            }
        };
        let live_tokens = "SELECT id FROM oauth_tokens WHERE revoked_at IS NULL ORDER BY id";
        let live_codes =
            "SELECT id FROM oauth_authorization_codes WHERE used_at IS NULL ORDER BY id";
        assert_eq!(remaining_ids(live_tokens).await, vec![1, 2, 3, 4]);
        assert_eq!(remaining_ids(live_codes).await, vec![1, 2]);

        db.execute_unprepared("DROP TRIGGER suppress_code_revocation")
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        super::revoke_role_delegated_credentials_in_tx(&tx, tenant, role)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(remaining_ids(live_tokens).await, vec![3, 4]);
        assert_eq!(remaining_ids(live_codes).await, vec![2]);
    }

    #[tokio::test]
    async fn credential_change_revokes_live_delegated_refresh_tokens() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_tokens::Entity)))
            .await
            .expect("oauth_tokens table");
        db.execute_unprepared(
            r#"CREATE TABLE oauth_authorization_codes (
                id TEXT PRIMARY KEY NOT NULL,
                app_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                tenant_id TEXT NOT NULL,
                code_hash TEXT NOT NULL,
                consent_id TEXT NULL,
                redirect_uri TEXT NOT NULL,
                scopes TEXT NOT NULL,
                code_challenge TEXT NOT NULL,
                code_challenge_method TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                used_at TEXT NULL,
                created_at TEXT NOT NULL
            )"#,
        )
        .await
        .expect("oauth_authorization_codes table");

        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let now = chrono::Utc::now();
        let token_id = Uuid::new_v4();
        oauth_tokens::ActiveModel {
            id: Set(token_id),
            app_id: Set(Uuid::new_v4()),
            user_id: Set(Some(user_id)),
            tenant_id: Set(tenant_id),
            token_hash: Set("delegated-refresh-hash".to_string()),
            family_id: Set(token_id),
            authorization_code_id: Set(None),
            grant_type: Set(super::AUTHORIZATION_CODE_GRANT.to_string()),
            token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
            consent_granted_at: Set(None),
            scopes: Set(serde_json::json!(["openid"])),
            expires_at: Set((now + chrono::Duration::days(1)).into()),
            revoked_at: Set(None),
            last_used_at: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .expect("insert delegated refresh token");

        let code_id = Uuid::new_v4();
        oauth_codes::ActiveModel {
            id: Set(code_id),
            app_id: Set(Uuid::new_v4()),
            user_id: Set(user_id),
            tenant_id: Set(tenant_id),
            code_hash: Set("pending-authorization-code".to_string()),
            consent_id: Set(None),
            redirect_uri: Set("https://client.example/callback".to_string()),
            scopes: Set(serde_json::json!(["openid"])),
            code_challenge: Set("challenge".to_string()),
            code_challenge_method: Set("S256".to_string()),
            expires_at: Set((now + chrono::Duration::minutes(10)).into()),
            used_at: Set(None),
            created_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .expect("insert pending authorization code");

        // Fail the second mutation after the token update has succeeded.
        // The owner must be able to roll back the entire credential change.
        db.execute_unprepared(
            "CREATE TRIGGER reject_code_invalidation BEFORE UPDATE OF used_at
             ON oauth_authorization_codes
             BEGIN SELECT RAISE(ABORT, 'injected code invalidation failure'); END;",
        )
        .await
        .expect("install failure trigger");
        let tx = db.begin().await.expect("begin failing revocation");
        assert!(
            super::revoke_user_delegated_tokens_in_tx(&tx, tenant_id, user_id, now)
                .await
                .is_err()
        );
        let staged = oauth_tokens::Entity::find_by_id(token_id)
            .one(&tx)
            .await
            .unwrap()
            .unwrap();
        assert!(
            staged.revoked_at.is_some(),
            "token update preceded the failed code update"
        );
        tx.rollback().await.expect("rollback failed revocation");
        let token = oauth_tokens::Entity::find_by_id(token_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let code = oauth_codes::Entity::find_by_id(code_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(token.revoked_at.is_none());
        assert!(code.used_at.is_none());
        db.execute_unprepared("DROP TRIGGER reject_code_invalidation")
            .await
            .expect("remove failure trigger");

        for (table, column) in [
            ("oauth_tokens", "revoked_at"),
            ("oauth_authorization_codes", "used_at"),
        ] {
            db.execute_unprepared(&format!(
                "CREATE TRIGGER suppress_credential_update BEFORE UPDATE OF {column} ON {table}
                 BEGIN SELECT RAISE(IGNORE); END"
            ))
            .await
            .unwrap();
            let tx = db.begin().await.unwrap();
            assert!(
                super::revoke_user_delegated_tokens_in_tx(&tx, tenant_id, user_id, now)
                    .await
                    .is_err(),
                "{table}"
            );
            tx.rollback().await.unwrap();
            assert!(
                oauth_tokens::Entity::find_by_id(token_id)
                    .one(&db)
                    .await
                    .unwrap()
                    .unwrap()
                    .revoked_at
                    .is_none()
            );
            assert!(
                oauth_codes::Entity::find_by_id(code_id)
                    .one(&db)
                    .await
                    .unwrap()
                    .unwrap()
                    .used_at
                    .is_none()
            );
            db.execute_unprepared("DROP TRIGGER suppress_credential_update")
                .await
                .unwrap();
        }
        let tx = db.begin().await.expect("begin revocation");
        let revoked = super::revoke_user_delegated_tokens_in_tx(&tx, tenant_id, user_id, now)
            .await
            .expect("revoke delegated tokens");
        assert_eq!(revoked, 1);
        tx.commit().await.expect("commit revocation");

        let stored = oauth_tokens::Entity::find_by_id(token_id)
            .one(&db)
            .await
            .expect("query token")
            .expect("token exists");
        assert!(stored.revoked_at.is_some());

        let stored_code = oauth_codes::Entity::find_by_id(code_id)
            .one(&db)
            .await
            .expect("query authorization code")
            .expect("authorization code exists");
        assert!(stored_code.used_at.is_some());

        let tx = db.begin().await.expect("begin repeat revocation");
        let second = super::revoke_user_delegated_tokens_in_tx(&tx, tenant_id, user_id, now)
            .await
            .expect("idempotent revoke");
        assert_eq!(second, 0);
        tx.commit().await.expect("commit repeat revocation");
    }

    #[tokio::test]
    async fn resolve_client_does_not_depend_on_presentation_translations() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(
            backend.build(&schema.create_table_from_entity(crate::models::tenants::Entity)),
        )
        .await
        .expect("tenants table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_apps::Entity)))
            .await
            .expect("OAuth apps table");

        let tenant_id = Uuid::new_v4();
        let mut tenant = crate::models::tenants::ActiveModel::new("Test tenant", "test-tenant");
        tenant.id = Set(tenant_id);
        tenant.insert(&db).await.expect("insert tenant");
        let app = app(
            serde_json::json!(["catalog:read"]),
            serde_json::json!(["client_credentials"]),
        );
        let client_id = app.client_id;
        // Insert at the entity level, bypassing the display-copy sync:
        // this test proves client resolution works without any
        // presentation translations being written.
        let mut active: crate::models::_entities::oauth_apps::ActiveModel = app.into();
        active.tenant_id = Set(tenant_id);
        active.insert(&db).await.expect("OAuth app");

        let request = TokenRequest {
            grant_type: "client_credentials".to_string(),
            client_id: Some(client_id.to_string()),
            client_secret: None,
            scope: Some("catalog:read".to_string()),
            code: None,
            redirect_uri: None,
            code_verifier: None,
            refresh_token: None,
        };

        let resolved = resolve_client(&db, tenant_id, &request)
            .await
            .expect("security client lookup");
        assert_eq!(resolved.client_id, client_id);
    }

    #[test]
    fn client_credentials_defaults_scopes_only_when_scope_is_omitted() {
        let app = app(
            serde_json::json!(["catalog:*", "profile"]),
            serde_json::json!(["client_credentials"]),
        );

        assert_eq!(
            validate_requested_scopes(&app, None).unwrap(),
            app.scopes_list()
        );
        assert_eq!(
            validate_requested_scopes(&app, Some("catalog:read")).unwrap(),
            vec!["catalog:read".to_string()]
        );
        for invalid in [
            "",
            "   \t",
            " profile",
            "profile ",
            "profile  catalog:read",
            "profile\rcatalog:read",
            "profile\u{00a0}catalog:read",
        ] {
            assert_eq!(
                validate_requested_scopes(&app, Some(invalid))
                    .unwrap_err()
                    .error,
                "invalid_scope"
            );
        }
    }

    #[test]
    fn client_credentials_rejects_missing_or_malformed_default_scopes() {
        for scopes in [
            serde_json::json!([]),
            serde_json::json!(null),
            serde_json::json!(["catalog:read", 42]),
        ] {
            let app = app(scopes, serde_json::json!(["client_credentials"]));
            assert_eq!(
                validate_requested_scopes(&app, None).unwrap_err().error,
                "invalid_scope"
            );
            assert_eq!(
                validate_requested_scopes(&app, Some("catalog:read"))
                    .unwrap_err()
                    .error,
                "invalid_scope"
            );
        }
    }

    #[test]
    fn bounded_scope_budget_rejects_oversized_persisted_policy_and_refresh_grant() {
        let mut too_many =
            vec!["catalog:read".to_owned(); rustok_api::context::MAX_OAUTH_SCOPE_COUNT + 1];
        too_many[0] = "catalog:*".into();
        let app = app(
            serde_json::json!(too_many),
            serde_json::json!(["client_credentials"]),
        );
        assert_eq!(
            validate_requested_scopes(&app, None).unwrap_err().error,
            "invalid_scope"
        );
        assert_eq!(
            validate_requested_scopes(&app, Some("catalog:read"))
                .unwrap_err()
                .error,
            "invalid_scope"
        );
        assert_eq!(
            scopes_for_refresh(&too_many, Some("catalog:read"))
                .unwrap_err()
                .error,
            "invalid_scope"
        );
    }

    #[test]
    fn empty_persisted_grant_cannot_be_exchanged_or_rotated() {
        let allowed = vec!["catalog:read".to_string()];
        assert_eq!(
            super::validate_scope_subset(&allowed, &[])
                .unwrap_err()
                .error,
            "invalid_scope"
        );
        for requested in [None, Some(""), Some("catalog:read")] {
            assert_eq!(
                scopes_for_refresh(&[], requested).unwrap_err().error,
                "invalid_scope"
            );
        }
    }

    #[test]
    fn client_credentials_rejects_partial_scope_truncation() {
        let app = app(
            serde_json::json!(["catalog:*"]),
            serde_json::json!(["client_credentials"]),
        );
        assert!(validate_requested_scopes(&app, Some("catalog:read")).is_ok());
        assert!(validate_requested_scopes(&app, Some("catalog:read admin:*")).is_err());
    }

    #[test]
    fn refresh_family_deadline_rejects_unrepresentable_timestamps() {
        let now = Utc::now();
        assert_eq!(
            refresh_family_deadline(now).expect("normal family"),
            now + chrono::Duration::days(90)
        );
        let invalid = refresh_family_deadline(chrono::DateTime::<Utc>::MAX_UTC)
            .expect_err("corrupt future timestamp must not panic");
        assert_eq!(invalid.error, "invalid_grant");
    }

    #[test]
    fn refresh_family_lifetime_rejects_future_and_exact_deadline() {
        let now = Utc::now();
        let mut family = super::RefreshTokenFamily {
            family_id: Uuid::new_v4(),
            created_at: now + chrono::Duration::seconds(1),
        };
        assert_eq!(
            super::ensure_refresh_family_live(&family, now)
                .unwrap_err()
                .error,
            "invalid_grant"
        );
        family.created_at = now;
        let deadline = refresh_family_deadline(now).unwrap();
        assert!(super::ensure_refresh_family_live(
            &family,
            deadline - chrono::Duration::nanoseconds(1),
        )
        .is_ok());
        assert_eq!(
            super::ensure_refresh_family_live(&family, deadline)
                .unwrap_err()
                .error,
            "invalid_grant"
        );
    }

    #[test]
    fn service_registration_uses_exact_signed_expiry_and_rejects_future_creation() {
        let config = crate::auth::test_auth_config(
            "test-secret-key-for-unit-tests-only-32bytes!".to_string(),
        );
        let mut client = app(
            serde_json::json!(["catalog:read", "catalog:write", "openid"]),
            serde_json::json!(["client_credentials"]),
        );
        client.app_type = "service".to_string();
        client.granted_permissions =
            serde_json::json!(["products:read", "users:manage", "settings:manage"]);
        let scopes = vec!["catalog:read".to_string()];
        let prepared = super::prepare_service_access_token(&client, &config, &scopes).unwrap();
        let claims = crate::auth::decode_access_token(&config, &prepared.access_token).unwrap();
        assert_eq!(
            super::infer_user_role_from_permissions(&client.parsed_granted_permissions().unwrap()),
            rustok_core::UserRole::Admin
        );
        assert_eq!(claims.role, rustok_core::UserRole::Customer);
        for scope in ["openid", "catalog:write"] {
            let requested = validate_requested_scopes(&client, Some(scope)).unwrap();
            let result = super::prepare_service_access_token(&client, &config, &requested);
            assert!(matches!(result, Err(error) if error.error == "invalid_scope"));
        }
        let expiry = super::prepared_token_expiry(&prepared.access_model).unwrap();
        let created = super::prepared_token_creation(&prepared.access_model).unwrap();
        assert_eq!(expiry.timestamp() as usize, claims.exp);
        assert_eq!(expiry.timestamp_subsec_nanos(), 0);
        assert_eq!(created.timestamp() as usize, claims.iat);
        assert!(
            super::validate_prepared_deadlines(
                &prepared,
                created - chrono::Duration::nanoseconds(1),
                None
            )
            .is_err()
        );
        assert_eq!(
            super::prepared_access_lifetime(
                &prepared.access_model,
                expiry - chrono::Duration::milliseconds(1999),
                prepared.expires_in,
            )
            .unwrap(),
            1
        );
        assert!(super::validate_prepared_deadlines(&prepared, expiry, None).is_err());
    }

    #[test]
    fn remaining_access_lifetime_is_bounded_and_never_advertises_zero() {
        let now = Utc::now();
        assert_eq!(
            super::remaining_access_lifetime(now + chrono::Duration::milliseconds(1999), now, 900,)
                .unwrap(),
            1
        );
        assert_eq!(
            super::remaining_access_lifetime(now + chrono::Duration::seconds(1000), now, 900,)
                .unwrap(),
            900
        );
        assert!(
            super::remaining_access_lifetime(now + chrono::Duration::milliseconds(999), now, 900,)
                .is_err()
        );
        assert!(super::remaining_access_lifetime(now, now, 900).is_err());
    }

    #[test]
    fn refresh_scope_is_never_widened_and_supports_narrowing() {
        let original = vec!["profile:read".to_string(), "email:read".to_string()];

        assert_eq!(scopes_for_refresh(&original, None).unwrap(), original);
        assert_eq!(
            scopes_for_refresh(&original, Some("profile:read")).unwrap(),
            vec!["profile:read".to_string()]
        );
        assert_eq!(
            scopes_for_refresh(&original, Some("email:read profile:read")).unwrap(),
            vec!["email:read".to_string(), "profile:read".to_string()]
        );
        assert_eq!(
            scopes_for_refresh(&original, Some("profile:read admin:write"))
                .unwrap_err()
                .error,
            "invalid_scope"
        );
        for invalid in [
            "",
            "   \t",
            " profile:read",
            "profile:read ",
            "profile:read  email:read",
            "profile:read\nemail:read",
            "profile:read\u{00a0}email:read",
        ] {
            assert_eq!(
                scopes_for_refresh(&original, Some(invalid))
                    .unwrap_err()
                    .error,
                "invalid_scope"
            );
        }
    }

    #[test]
    fn refresh_requires_explicit_grant() {
        let app = app(
            serde_json::json!(["profile"]),
            serde_json::json!(["authorization_code"]),
        );
        assert!(require_grant(&app, REFRESH_TOKEN_GRANT).is_err());
    }

    #[test]
    fn auto_created_apps_also_require_an_explicit_refresh_grant() {
        let mut auto_app = app(
            serde_json::json!(["profile"]),
            serde_json::json!(["authorization_code"]),
        );
        auto_app.auto_created = true;
        assert!(require_grant(&auto_app, REFRESH_TOKEN_GRANT).is_err());

        auto_app.grant_types = serde_json::json!(["authorization_code", "refresh_token"]);
        assert!(require_grant(&auto_app, REFRESH_TOKEN_GRANT).is_ok());
    }

    #[tokio::test]
    async fn refresh_rotation_consumes_a_token_exactly_once() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        db.execute_unprepared(
            "CREATE TABLE auth_application_clock (id INTEGER PRIMARY KEY, host_ms BIGINT NOT NULL, database_ms BIGINT NOT NULL)",
        )
        .await
        .expect("application clock table");
        db.execute_unprepared("INSERT INTO auth_application_clock VALUES (1, 0, 0)")
            .await
            .expect("application clock floor");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(tenants::Entity)))
            .await
            .expect("tenants table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_apps::Entity)))
            .await
            .expect("OAuth apps table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(users::Entity)))
            .await
            .expect("users table");
        db.execute_unprepared(
            r#"CREATE TABLE oauth_tokens (
                id TEXT PRIMARY KEY NOT NULL,
                app_id TEXT NOT NULL,
                user_id TEXT NULL,
                tenant_id TEXT NOT NULL,
                token_hash TEXT NOT NULL,
                grant_type TEXT NOT NULL,
                scopes TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                revoked_at TEXT NULL,
                last_used_at TEXT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                family_id TEXT NOT NULL,
                authorization_code_id TEXT NULL,
                token_kind TEXT NOT NULL DEFAULT 'refresh',
                consent_granted_at TEXT NULL
            )"#,
        )
        .await
        .expect("OAuth token table");

        let tenant_id = Uuid::new_v4();
        let mut tenant = tenants::ActiveModel::new("Refresh test tenant", "refresh-test-tenant");
        tenant.id = Set(tenant_id);
        tenant.insert(&db).await.expect("insert tenant");
        let app_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let mut client = app(
            serde_json::json!(["profile"]),
            serde_json::json!(["authorization_code", "refresh_token"]),
        );
        client.id = app_id;
        client.tenant_id = tenant_id;
        // This test exercises refresh CAS, not consent enforcement.
        // A first-party client supports delegated refresh without consent;
        // a service client is forbidden from using the refresh grant.
        client.app_type = "first_party".to_string();
        let active_app: crate::models::_entities::oauth_apps::ActiveModel = client.clone().into();
        active_app.insert(&db).await.expect("insert OAuth app");
        let mut subject = users::ActiveModel::new(
            tenant_id,
            "refresh-rotation@example.com",
            "unused-password-hash",
        );
        subject.id = Set(user_id);
        subject.insert(&db).await.expect("insert OAuth subject");

        let now = chrono::Utc::now();
        let current_id = Uuid::new_v4();
        let current = oauth_tokens::ActiveModel {
            id: Set(current_id),
            app_id: Set(app_id),
            user_id: Set(Some(user_id)),
            tenant_id: Set(tenant_id),
            token_hash: Set("current-hash".to_string()),
            family_id: Set(current_id),
            authorization_code_id: Set(None),
            grant_type: Set("authorization_code".to_string()),
            token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
            consent_granted_at: Set(None),
            scopes: Set(serde_json::json!(["profile"])),
            expires_at: Set((now + chrono::Duration::hours(1)).into()),
            revoked_at: Set(None),
            last_used_at: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .expect("current refresh token");

        let replacement = |hash: &str| PreparedOAuthTokens {
            access_token: "access".to_string(),
            access_model: oauth_tokens::ActiveModel {
                id: Set(Uuid::new_v4()),
                app_id: Set(current.app_id),
                user_id: Set(current.user_id),
                tenant_id: Set(current.tenant_id),
                token_hash: Set(format!("access-{hash}")),
                family_id: Set(current_id),
                authorization_code_id: Set(None),
                grant_type: Set("authorization_code".to_string()),
                token_kind: Set(oauth_tokens::TOKEN_KIND_ACCESS.to_string()),
                consent_granted_at: Set(None),
                scopes: Set(serde_json::json!(["profile"])),
                expires_at: Set((now + chrono::Duration::minutes(15)).into()),
                revoked_at: Set(None),
                last_used_at: Set(None),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            },
            refresh_token: Some("refresh".to_string()),
            refresh_model: Some(oauth_tokens::ActiveModel {
                id: Set(Uuid::new_v4()),
                app_id: Set(current.app_id),
                user_id: Set(current.user_id),
                tenant_id: Set(current.tenant_id),
                token_hash: Set(hash.to_string()),
                family_id: Set(current_id),
                authorization_code_id: Set(None),
                grant_type: Set("authorization_code".to_string()),
                token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
                consent_granted_at: Set(None),
                scopes: Set(serde_json::json!(["profile"])),
                expires_at: Set((now + chrono::Duration::hours(1)).into()),
                revoked_at: Set(None),
                last_used_at: Set(None),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }),
            consent_granted_at: None,
            expires_in: 900,
        };

        // The final clock sample fails after both replacement rows were
        // written. Neither consumption nor the replacement may survive.
        let samples = std::sync::atomic::AtomicUsize::new(0);
        let failing_clock = || {
            if samples.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 3 {
                Err(super::OAuthTokenProtocolError::server_error(
                    "injected clock fault",
                ))
            } else {
                test_clock()
            }
        };
        let error = commit_refresh_rotation(
            &db,
            &client,
            &current,
            &replacement("clock-fault"),
            false,
            true,
            &failing_clock,
        )
        .await
        .expect_err("clock fault before commit must abort rotation");
        assert_eq!(error.error, "server_error");
        assert_eq!(samples.load(std::sync::atomic::Ordering::SeqCst), 4);
        assert_eq!(oauth_tokens::Entity::find().count(&db).await.unwrap(), 1);
        assert!(
            oauth_tokens::Entity::find_by_id(current.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .revoked_at
                .is_none()
        );

        assert!(
            oauth_apps::Entity::find_by_id(app_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .last_used_at
                .is_none(),
            "a failed rotation cannot publish usage telemetry"
        );

        // All statements can succeed while a later write silently changes
        // a credential. Fault injection must roll back the entire rotation.
        for mutation in [
            "UPDATE oauth_tokens SET revoked_at = NEW.created_at WHERE id = NEW.id",
            "UPDATE oauth_tokens SET scopes = '[\"other\"]' WHERE token_hash = 'settlement-fault'",
            "UPDATE oauth_tokens SET last_used_at = NULL WHERE token_hash = 'current-hash'",
            "UPDATE oauth_apps SET is_active = FALSE WHERE id = NEW.app_id",
            "UPDATE oauth_apps SET last_used_at = NULL WHERE id = NEW.app_id",
            "UPDATE tenants SET is_active = FALSE WHERE id = NEW.tenant_id",
            "UPDATE users SET password_hash = 'different-fixture-hash' WHERE id = NEW.user_id",
        ] {
            db.execute_unprepared(&format!(
                "CREATE TRIGGER alter_rotation_settlement AFTER INSERT ON oauth_tokens
                 WHEN NEW.token_kind = 'access' BEGIN {mutation}; END;"
            ))
            .await
            .expect("inject settlement mutation");
            let error = commit_refresh_rotation(
                &db,
                &client,
                &current,
                &replacement("settlement-fault"),
                false,
                true,
                &test_clock,
            )
            .await
            .expect_err("changed durable settlement must abort rotation");
            assert_eq!(error.error, "server_error");
            assert!(error.description.contains("expected settlement"));
            assert_eq!(oauth_tokens::Entity::find().count(&db).await.unwrap(), 1);
            assert_eq!(
                oauth_tokens::Entity::find_by_id(current.id)
                    .one(&db)
                    .await
                    .unwrap()
                    .unwrap(),
                current
            );
            let persisted_app = oauth_apps::Entity::find_by_id(app_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert!(persisted_app.is_active);
            assert!(persisted_app.last_used_at.is_none());
            db.execute_unprepared("DROP TRIGGER alter_rotation_settlement")
                .await
                .expect("remove settlement mutation");
        }

        db.execute_unprepared(
            "CREATE TRIGGER fail_exchange_usage BEFORE UPDATE OF last_used_at ON oauth_apps
             BEGIN SELECT RAISE(FAIL, 'injected usage write failure'); END;",
        )
        .await
        .expect("inject usage write failure");
        commit_refresh_rotation(
            &db,
            &client,
            &current,
            &replacement("replacement-1"),
            false,
            true,
            &test_clock,
        )
        .await
        .expect("first rotation survives a rolled-back usage write");
        db.execute_unprepared("DROP TRIGGER fail_exchange_usage")
            .await
            .expect("remove usage write failure");
        assert!(
            oauth_apps::Entity::find_by_id(app_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .last_used_at
                .is_none()
        );

        // The replacement remains individually unexpired, but its original
        // family may cross the absolute deadline while issuance is in flight.
        let successor = oauth_tokens::Entity::find()
            .filter(oauth_tokens::Column::TokenHash.eq("replacement-1"))
            .one(&db)
            .await
            .expect("reload successor")
            .expect("successor exists");
        let fork_id = Uuid::new_v4();
        let mut fork: oauth_tokens::ActiveModel = successor.clone().into();
        fork.id = Set(fork_id);
        fork.token_hash = Set("forked-refresh".to_string());
        fork.insert(&db)
            .await
            .expect("insert inconsistent live branch");
        let error = commit_refresh_rotation(
            &db,
            &client,
            &successor,
            &replacement("replacement-forked"),
            false,
            false,
            &test_clock,
        )
        .await
        .expect_err("a forked lineage must not rotate either live branch");
        assert_eq!(error.error, "invalid_grant");
        assert!(error.description.contains("multiple unrevoked branches"));
        for id in [successor.id, fork_id] {
            assert!(
                oauth_tokens::Entity::find_by_id(id)
                    .one(&db)
                    .await
                    .unwrap()
                    .unwrap()
                    .revoked_at
                    .is_none()
            );
        }
        // The schema rejects even expired unrevoked forks. The runtime
        // must not silently ignore one in a legacy/corrupt store.
        let mut expired_fork: oauth_tokens::ActiveModel = oauth_tokens::Entity::find_by_id(fork_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .into();
        expired_fork.created_at = Set((now - chrono::Duration::minutes(2)).into());
        expired_fork.expires_at = Set((now - chrono::Duration::minutes(1)).into());
        expired_fork
            .update(&db)
            .await
            .expect("expire injected fork");
        let error = commit_refresh_rotation(
            &db,
            &client,
            &successor,
            &replacement("replacement-expired-fork"),
            false,
            true,
            &test_clock,
        )
        .await
        .expect_err("expired unrevoked branch must block rotation");
        assert_eq!(error.error, "invalid_grant");
        assert!(error.description.contains("multiple unrevoked branches"));
        assert_eq!(oauth_tokens::Entity::find().count(&db).await.unwrap(), 4);
        assert_eq!(
            oauth_tokens::Entity::find_by_id(successor.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap(),
            successor
        );
        oauth_tokens::Entity::delete_by_id(fork_id)
            .exec(&db)
            .await
            .expect("remove injected fork");

        let mut root: oauth_tokens::ActiveModel = oauth_tokens::Entity::find_by_id(current_id)
            .one(&db)
            .await
            .expect("reload family root")
            .expect("family root exists")
            .into();
        root.created_at = Set((now
            - chrono::Duration::days(USER_REFRESH_FAMILY_ABSOLUTE_LIFETIME_DAYS + 1))
        .into());
        let expired_root = root.update(&db).await.expect("expire family root");
        let expired_family = commit_refresh_rotation(
            &db,
            &client,
            &successor,
            &replacement("replacement-expired-family"),
            false,
            false,
            &test_clock,
        )
        .await
        .expect_err("rotation must recheck the absolute family deadline under lock");
        assert_eq!(expired_family.error, "invalid_grant");
        assert!(expired_family.description.contains("maximum lifetime"));
        let unchanged = oauth_tokens::Entity::find_by_id(successor.id)
            .one(&db)
            .await
            .expect("reload successor")
            .expect("successor remains present");
        assert!(unchanged.revoked_at.is_none());
        assert_eq!(oauth_tokens::Entity::find().count(&db).await.unwrap(), 3);

        let mut root: oauth_tokens::ActiveModel = expired_root.into();
        root.created_at = Set((now
            - chrono::Duration::days(USER_REFRESH_FAMILY_ABSOLUTE_LIFETIME_DAYS)
            + chrono::Duration::seconds(5))
        .into());
        let nearly_expired_root = root.update(&db).await.expect("shorten family lifetime");
        let error = commit_refresh_rotation(
            &db,
            &client,
            &successor,
            &replacement("replacement-over-deadline"),
            false,
            false,
            &test_clock,
        )
        .await
        .expect_err("prepared credentials must not exceed the current absolute cap");
        assert_eq!(error.error, "invalid_grant");
        assert!(
            oauth_tokens::Entity::find_by_id(successor.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .revoked_at
                .is_none()
        );

        let mut root: oauth_tokens::ActiveModel = nearly_expired_root.into();
        root.created_at = Set(current.created_at);
        let root = root
            .update(&db)
            .await
            .expect("restore family root for replay test");
        let rotated_at = root.revoked_at.unwrap().with_timezone(&Utc);
        assert!(super::within_refresh_rotation_grace(&root, rotated_at));
        assert!(!super::within_refresh_rotation_grace(
            &root,
            rotated_at + chrono::Duration::seconds(30),
        ));
        assert!(!super::within_refresh_rotation_grace(
            &root,
            rotated_at - chrono::Duration::nanoseconds(1),
        ));
        let mut explicitly_revoked = root;
        explicitly_revoked.last_used_at = None;
        assert!(!super::within_refresh_rotation_grace(
            &explicitly_revoked,
            rotated_at
        ));

        let replay = commit_refresh_rotation(
            &db,
            &client,
            &current,
            &replacement("replacement-2"),
            false,
            false,
            &test_clock,
        )
        .await
        .expect_err("refresh token replay must fail");

        assert_eq!(replay.error, "invalid_grant");
        assert_eq!(
            oauth_tokens::Entity::find()
                .count(&db)
                .await
                .expect("token count"),
            3
        );

        let wrong = commit_refresh_rotation(
            &db,
            &client,
            &current,
            &replacement("wrong-proof"),
            false,
            true,
            &test_clock,
        )
        .await
        .expect_err("wrong proof must not recover");
        assert_eq!(wrong.error, "invalid_grant");
        let mut altered_scope = replacement("replacement-1");
        altered_scope.access_model.scopes = Set(serde_json::json!(["other"]));
        assert!(
            commit_refresh_rotation(
                &db,
                &client,
                &current,
                &altered_scope,
                false,
                true,
                &test_clock,
            )
            .await
            .is_err()
        );
        // An access-row insertion may have side effects inside the same
        // transaction (fault injection here). Never commit recovery if the
        // previously proven successor was revoked by that write.
        db.execute_unprepared(
            "CREATE TRIGGER revoke_successor_on_recovery AFTER INSERT ON oauth_tokens
             WHEN NEW.token_kind = 'access'
             BEGIN UPDATE oauth_tokens SET revoked_at = NEW.created_at
             WHERE token_hash = 'replacement-1'; END;",
        )
        .await
        .expect("inject successor mutation");
        let error = commit_refresh_rotation(
            &db,
            &client,
            &current,
            &replacement("replacement-1"),
            false,
            true,
            &test_clock,
        )
        .await
        .expect_err("changed refresh head must abort recovery");
        assert_eq!(error.error, "invalid_grant");
        assert_eq!(oauth_tokens::Entity::find().count(&db).await.unwrap(), 3);
        assert_eq!(
            oauth_tokens::Entity::find_by_id(successor.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap(),
            successor
        );
        db.execute_unprepared("DROP TRIGGER revoke_successor_on_recovery")
            .await
            .expect("remove successor mutation");

        db.execute_unprepared(
            "CREATE TRIGGER disable_app_on_recovery AFTER INSERT ON oauth_tokens
             WHEN NEW.token_kind = 'access'
             BEGIN UPDATE oauth_apps SET is_active = FALSE WHERE id = NEW.app_id; END;",
        )
        .await
        .expect("inject application mutation");
        let error = commit_refresh_rotation(
            &db,
            &client,
            &current,
            &replacement("replacement-1"),
            false,
            true,
            &test_clock,
        )
        .await
        .expect_err("changed application must abort recovery");
        assert_eq!(error.error, "server_error");
        assert!(error.description.contains("OAuth app differs"));
        assert_eq!(oauth_tokens::Entity::find().count(&db).await.unwrap(), 3);
        assert!(
            oauth_apps::Entity::find_by_id(app_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .is_active()
        );
        db.execute_unprepared("DROP TRIGGER disable_app_on_recovery")
            .await
            .expect("remove application mutation");

        let mut recovery = replacement("replacement-1");
        recovery.access_model.token_hash = Set("recovered-access-hash".to_string());
        let window =
            commit_refresh_rotation(&db, &client, &current, &recovery, false, true, &test_clock)
                .await
                .expect("matching proof recovers")
                .expect("recovery window");
        assert!(window.ensure_live(window.rotated_at).is_ok());
        assert!(window.ensure_live(window.deadline).is_err());
        super::revalidate_oauth_publication(
            &db,
            &client,
            &recovery,
            Some(&window),
            false,
            &test_clock,
        )
        .await
        .expect("recovery publication uses the actual committed successor");
        let retained = oauth_tokens::Entity::find_by_id(successor.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(retained, successor);
        assert_eq!(
            oauth_tokens::Entity::find()
                .filter(oauth_tokens::Column::TokenKind.eq(oauth_tokens::TOKEN_KIND_REFRESH))
                .count(&db)
                .await
                .unwrap(),
            2
        );
        assert_eq!(oauth_tokens::Entity::find().count(&db).await.unwrap(), 4);

        // Once B rotates to C, the proof for A cannot recover B or C.
        let next_hash = "next-generation-refresh";
        let next_prepared = replacement(next_hash);
        commit_refresh_rotation(
            &db,
            &client,
            &successor,
            &next_prepared,
            false,
            false,
            &test_clock,
        )
        .await
        .expect("rotate successor");
        let publication_error = super::revalidate_oauth_publication(
            &db,
            &client,
            &recovery,
            Some(&window),
            false,
            &test_clock,
        )
        .await
        .expect_err("superseded recovery must not publish the revoked bearer");
        assert_eq!(publication_error.error, "invalid_grant");
        super::revalidate_oauth_publication(&db, &client, &next_prepared, None, false, &test_clock)
            .await
            .expect("publication rejection must not revoke the newer head");
        let used_app = oauth_apps::Entity::find_by_id(app_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let used_at = used_app.last_used_at.expect("rotation records usage");
        let tx = db.begin().await.expect("usage transaction");
        super::OAuthAppService::record_exchange_usage(
            &tx,
            &used_app,
            used_at - chrono::Duration::seconds(1),
        )
        .await
        .expect("older usage is a no-op");
        tx.commit().await.expect("commit usage no-op");
        assert_eq!(
            oauth_apps::Entity::find_by_id(app_id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .last_used_at,
            Some(used_at)
        );
        let error = commit_refresh_rotation(
            &db,
            &client,
            &current,
            &replacement("replacement-1"),
            false,
            true,
            &test_clock,
        )
        .await
        .expect_err("superseded successor must not recover");
        assert_eq!(error.error, "invalid_grant");
        let next = oauth_tokens::Entity::find()
            .filter(oauth_tokens::Column::TokenHash.eq(next_hash))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(next.revoked_at.is_none());

        // Model a request admitted before grace elapsed, then delayed.
        let past = (Utc::now() - chrono::Duration::seconds(31)).fixed_offset();
        let mut old: oauth_tokens::ActiveModel = oauth_tokens::Entity::find_by_id(current_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .into();
        old.created_at = Set(past - chrono::Duration::seconds(1));
        old.revoked_at = Set(Some(past));
        old.last_used_at = Set(Some(past));
        let old = old.update(&db).await.expect("age historical rotation");
        let delayed = commit_refresh_rotation(
            &db,
            &client,
            &old,
            &replacement("replacement-1"),
            false,
            true,
            &test_clock,
        )
        .await
        .expect_err("admitted recovery must not succeed beyond grace");
        assert_eq!(delayed.error, "invalid_grant");
        assert!(
            oauth_tokens::Entity::find_by_id(next.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .revoked_at
                .is_none()
        );

        let mut changed_subject: users::ActiveModel = users::Entity::find_by_id(user_id)
            .one(&db)
            .await
            .expect("load refresh subject")
            .expect("refresh subject exists")
            .into();
        changed_subject.password_changed_at =
            Set(Some((now + chrono::Duration::seconds(2)).into()));
        changed_subject
            .update(&db)
            .await
            .expect("record password change");
        assert_eq!(
            super::revalidate_oauth_publication(
                &db,
                &client,
                &next_prepared,
                None,
                false,
                &test_clock,
            )
            .await
            .expect_err("publication must observe the changed password epoch")
            .error,
            "invalid_grant",
        );

        let pre_change_id = Uuid::new_v4();
        let pre_change = oauth_tokens::ActiveModel {
            id: Set(pre_change_id),
            app_id: Set(app_id),
            user_id: Set(Some(user_id)),
            tenant_id: Set(tenant_id),
            token_hash: Set("pre-change-refresh".to_string()),
            family_id: Set(current_id),
            authorization_code_id: Set(None),
            grant_type: Set("authorization_code".to_string()),
            token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
            consent_granted_at: Set(None),
            scopes: Set(serde_json::json!(["profile"])),
            expires_at: Set((now + chrono::Duration::hours(1)).into()),
            revoked_at: Set(None),
            last_used_at: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .expect("insert pre-change refresh token");
        let stale_credential = commit_refresh_rotation(
            &db,
            &client,
            &pre_change,
            &replacement("replacement-after-password-change"),
            false,
            false,
            &test_clock,
        )
        .await
        .expect_err("refresh issued before password change must fail");
        assert_eq!(stale_credential.error, "invalid_grant");
        let unchanged = oauth_tokens::Entity::find_by_id(pre_change_id)
            .one(&db)
            .await
            .expect("reload pre-change token")
            .expect("pre-change token exists");
        assert!(
            unchanged.revoked_at.is_none(),
            "rejected stale refresh must not consume the credential"
        );
    }

    #[tokio::test]
    async fn authorization_code_replay_revokes_only_its_scoped_lineage() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        db.execute_unprepared(
            "CREATE TABLE auth_application_clock (id INTEGER PRIMARY KEY, host_ms BIGINT NOT NULL, database_ms BIGINT NOT NULL)",
        )
        .await
        .expect("application clock table");
        db.execute_unprepared("INSERT INTO auth_application_clock VALUES (1, 0, 0)")
            .await
            .expect("application clock floor");
        let backend = db.get_database_backend();
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(tenants::Entity)))
            .await
            .expect("tenants table");
        db.execute_raw(backend.build(&schema.create_table_from_entity(oauth_apps::Entity)))
            .await
            .expect("oauth_apps table");
        db.execute_unprepared(
            r#"CREATE TABLE oauth_tokens (
                id TEXT PRIMARY KEY NOT NULL,
                app_id TEXT NOT NULL,
                user_id TEXT NULL,
                tenant_id TEXT NOT NULL,
                token_hash TEXT NOT NULL,
                family_id TEXT NOT NULL,
                authorization_code_id TEXT NULL,
                grant_type TEXT NOT NULL,
                scopes TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                revoked_at TEXT NULL,
                last_used_at TEXT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                token_kind TEXT NOT NULL DEFAULT 'refresh',
                consent_granted_at TEXT NULL
            )"#,
        )
        .await
        .expect("create token table");
        db.execute_unprepared(
            r#"CREATE TABLE oauth_authorization_codes (
                id TEXT PRIMARY KEY NOT NULL,
                app_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                tenant_id TEXT NOT NULL,
                code_hash TEXT NOT NULL,
                consent_id TEXT NULL,
                redirect_uri TEXT NOT NULL,
                scopes TEXT NOT NULL,
                code_challenge TEXT NOT NULL,
                code_challenge_method TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                used_at TEXT NULL,
                created_at TEXT NOT NULL
            )"#,
        )
        .await
        .expect("create authorization-code table");
        let code_id = Uuid::new_v4();
        let app_id = Uuid::new_v4();
        let tenant_id = Uuid::new_v4();
        let user_id = Uuid::new_v4();
        let mut tenant = tenants::ActiveModel::new("Code replay tenant", "code-replay-tenant");
        tenant.id = Set(tenant_id);
        let tenant = tenant.insert(&db).await.expect("insert tenant");
        let mut client = app(
            serde_json::json!(["openid"]),
            serde_json::json!(["authorization_code", "refresh_token"]),
        );
        client.id = app_id;
        client.tenant_id = tenant_id;
        let active_app: crate::models::_entities::oauth_apps::ActiveModel = client.clone().into();
        active_app.insert(&db).await.expect("insert OAuth app");
        let now = Utc::now();
        let mut ids = Vec::new();
        for (index, (token_app, token_tenant, token_user, token_code)) in [
            (app_id, tenant_id, user_id, code_id),
            (app_id, tenant_id, user_id, code_id),
            (Uuid::new_v4(), tenant_id, user_id, code_id),
            (app_id, Uuid::new_v4(), user_id, code_id),
            (app_id, tenant_id, Uuid::new_v4(), code_id),
            (app_id, tenant_id, user_id, Uuid::new_v4()),
        ]
        .into_iter()
        .enumerate()
        {
            let id = Uuid::new_v4();
            ids.push(id);
            oauth_tokens::ActiveModel {
                id: Set(id),
                app_id: Set(token_app),
                user_id: Set(Some(token_user)),
                tenant_id: Set(token_tenant),
                token_hash: Set(format!("code-family-{index}")),
                family_id: Set(id),
                authorization_code_id: Set(Some(token_code)),
                grant_type: Set(super::AUTHORIZATION_CODE_GRANT.to_string()),
                token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
                consent_granted_at: Set(None),
                scopes: Set(serde_json::json!(["openid"])),
                expires_at: Set((now + chrono::Duration::days(1)).into()),
                revoked_at: Set(None),
                last_used_at: Set(None),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(&db)
            .await
            .expect("insert token");
        }
        let code = oauth_codes::Model {
            id: code_id,
            app_id,
            user_id,
            tenant_id,
            code_hash: "code-hash".to_string(),
            consent_id: None,
            redirect_uri: "https://client.example/callback".to_string(),
            scopes: serde_json::json!(["openid"]),
            code_challenge: "challenge".to_string(),
            code_challenge_method: "S256".to_string(),
            expires_at: (now + chrono::Duration::minutes(5)).into(),
            used_at: Some(now.into()),
            created_at: now.into(),
        };
        let stored_code: oauth_codes::ActiveModel = code.clone().into();
        stored_code
            .insert(&db)
            .await
            .expect("persist used authorization code");
        let mut inactive_tenant: tenants::ActiveModel = tenant.clone().into();
        inactive_tenant.is_active = Set(false);
        inactive_tenant
            .update(&db)
            .await
            .expect("deactivate replay tenant");

        // A client authenticated with a superseded secret must not revoke
        // the lineage, even when it knows the original authorization code.
        let mut stale_client = client.clone();
        stale_client.client_secret_hash = Some("superseded-hash".to_string());
        let error = super::revoke_authorization_code_family(&db, &stale_client, &code, &test_clock)
            .await
            .expect_err("stale client cannot authorize replay revocation");
        assert_eq!(error.error, "invalid_client");
        for id in &ids[0..2] {
            assert!(
                oauth_tokens::Entity::find_by_id(*id)
                    .one(&db)
                    .await
                    .expect("lookup")
                    .expect("token")
                    .revoked_at
                    .is_none()
            );
        }

        // A clock/lease fault on either side of the write must prevent a
        // committed replay effect. Inject errors without poisoning the
        // process-wide production clock latch shared by other tests.
        for fail_at in [0, 1] {
            let observations = std::sync::atomic::AtomicUsize::new(0);
            let clock = || {
                if observations.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == fail_at {
                    Err(super::OAuthTokenProtocolError::server_error(
                        "injected clock failure",
                    ))
                } else {
                    test_clock()
                }
            };
            let error = super::revoke_authorization_code_family(&db, &client, &code, &clock)
                .await
                .expect_err("unavailable replay clock must abort settlement");
            assert_eq!(error.error, "server_error");
            assert_eq!(
                observations.load(std::sync::atomic::Ordering::SeqCst),
                fail_at + 1
            );
            for id in &ids[0..2] {
                let stored = oauth_tokens::Entity::find_by_id(*id)
                    .one(&db)
                    .await
                    .expect("lookup after clock failure")
                    .expect("token");
                assert!(stored.revoked_at.is_none());
                assert_eq!(stored.updated_at, stored.created_at);
            }
        }

        // A persistence error must be observable: replay revocation must not
        // silently report a security effect that the database did not commit.
        db.execute_unprepared(
            "CREATE TRIGGER fail_code_replay_revocation BEFORE UPDATE ON oauth_tokens
             BEGIN SELECT RAISE(FAIL, 'simulated code replay persistence failure'); END;",
        )
        .await
        .expect("create revocation fault injection");
        let error = super::revoke_authorization_code_family(&db, &client, &code, &test_clock)
            .await
            .expect_err("a failed code replay revocation must propagate");
        assert_eq!(error.error, "server_error");
        for id in &ids[0..2] {
            assert!(
                oauth_tokens::Entity::find_by_id(*id)
                    .one(&db)
                    .await
                    .expect("lookup after failed replay")
                    .expect("token still present")
                    .revoked_at
                    .is_none(),
                "failed replay revocation must not claim a committed effect"
            );
        }
        db.execute_unprepared("DROP TRIGGER fail_code_replay_revocation")
            .await
            .expect("remove revocation fault injection");
        super::revoke_authorization_code_family(&db, &client, &code, &test_clock)
            .await
            .expect("replay revocation succeeds after retry");

        for (index, id) in ids.into_iter().enumerate() {
            let stored = oauth_tokens::Entity::find_by_id(id)
                .one(&db)
                .await
                .expect("load token")
                .expect("token exists");
            assert_eq!(stored.revoked_at.is_some(), index < 2);
        }
        super::revoke_authorization_code_family(&db, &client, &code, &test_clock)
            .await
            .expect("replay revocation is idempotent");
    }

    #[tokio::test]
    async fn refresh_family_requires_a_consistent_root() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("connect sqlite");
        db.execute_unprepared(
            r#"CREATE TABLE oauth_tokens (
                id TEXT PRIMARY KEY NOT NULL,
                app_id TEXT NOT NULL,
                user_id TEXT NULL,
                tenant_id TEXT NOT NULL,
                token_hash TEXT NOT NULL,
                family_id TEXT NOT NULL,
                authorization_code_id TEXT NULL,
                grant_type TEXT NOT NULL,
                scopes TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                revoked_at TEXT NULL,
                last_used_at TEXT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                token_kind TEXT NOT NULL DEFAULT 'refresh',
                consent_granted_at TEXT NULL
            )"#,
        )
        .await
        .expect("create token table");
        let now = Utc::now();
        let token = oauth_tokens::ActiveModel {
            id: Set(Uuid::new_v4()),
            app_id: Set(Uuid::new_v4()),
            user_id: Set(Some(Uuid::new_v4())),
            tenant_id: Set(Uuid::new_v4()),
            token_hash: Set("orphan-family".to_string()),
            family_id: Set(Uuid::new_v4()),
            authorization_code_id: Set(None),
            grant_type: Set(super::AUTHORIZATION_CODE_GRANT.to_string()),
            token_kind: Set(oauth_tokens::TOKEN_KIND_REFRESH.to_string()),
            consent_granted_at: Set(None),
            scopes: Set(serde_json::json!(["openid"])),
            expires_at: Set((now + chrono::Duration::days(1)).into()),
            revoked_at: Set(None),
            last_used_at: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .expect("insert token");

        let error = super::resolve_refresh_family(&db, &token, &test_clock)
            .await
            .expect_err("missing family root must not reset the absolute lifetime cap");
        assert_eq!(error.error, "invalid_grant");

        let root_id = token.family_id;
        let mut root: oauth_tokens::ActiveModel = token.clone().into();
        root.id = Set(root_id);
        root.token_hash = Set("family-root".to_string());
        root.family_id = Set(Uuid::new_v4());
        root.created_at = Set((now - chrono::Duration::days(1)).into());
        let root = root.insert(&db).await.expect("insert referenced row");
        assert_eq!(
            super::resolve_refresh_family(&db, &token, &test_clock)
                .await
                .unwrap_err()
                .error,
            "invalid_grant",
            "a descendant cannot serve as another family's root"
        );

        let mut root: oauth_tokens::ActiveModel = root.into();
        root.family_id = Set(root_id);
        root.created_at = Set((now + chrono::Duration::days(1)).into());
        let root = root.update(&db).await.expect("update referenced row");
        assert_eq!(
            super::resolve_refresh_family(&db, &token, &test_clock)
                .await
                .unwrap_err()
                .error,
            "invalid_grant",
            "a root cannot be newer than its descendant"
        );

        let mut root: oauth_tokens::ActiveModel = root.into();
        root.created_at = Set((now - chrono::Duration::days(1)).into());
        root.authorization_code_id = Set(Some(Uuid::new_v4()));
        let root = root.update(&db).await.expect("change root code");
        assert_eq!(
            super::resolve_refresh_family(&db, &token, &test_clock)
                .await
                .unwrap_err()
                .error,
            "invalid_grant",
            "a root must retain the original authorization-code identity"
        );

        let mut root: oauth_tokens::ActiveModel = root.into();
        root.authorization_code_id = Set(token.authorization_code_id);
        root.family_id = Set(root_id);
        let root = root.update(&db).await.expect("restore root identity");
        assert_eq!(
            super::resolve_refresh_family(&db, &token, &test_clock)
                .await
                .unwrap_err()
                .error,
            "invalid_grant",
            "a live root cannot have a live descendant"
        );

        let mut root: oauth_tokens::ActiveModel = root.into();
        let rotated_at = (now - chrono::Duration::seconds(1)).fixed_offset();
        root.revoked_at = Set(Some(rotated_at));
        root.last_used_at = Set(Some(rotated_at));
        root.consent_granted_at = Set(Some(rotated_at));
        let root = root
            .update(&db)
            .await
            .expect("inject a foreign consent epoch");
        assert_eq!(
            super::resolve_refresh_family(&db, &token, &test_clock)
                .await
                .unwrap_err()
                .error,
            "invalid_grant",
            "a descendant cannot adopt another consent epoch"
        );
        let mut root: oauth_tokens::ActiveModel = root.into();
        root.consent_granted_at = Set(token.consent_granted_at);
        root.scopes = Set(serde_json::json!(["profile"]));
        let root = root
            .update(&db)
            .await
            .expect("inject widened descendant scopes");
        assert_eq!(
            super::resolve_refresh_family(&db, &token, &test_clock)
                .await
                .unwrap_err()
                .error,
            "invalid_grant",
            "a descendant cannot exceed the original family scopes"
        );

        let mut root: oauth_tokens::ActiveModel = root.into();
        root.scopes = Set(token.scopes.clone());
        root.family_id = Set(root_id);
        let root = root
            .update(&db)
            .await
            .expect("restore valid canonical root");
        let family = super::resolve_refresh_family(&db, &token, &test_clock)
            .await
            .expect("valid canonical root");
        assert_eq!(family.family_id, root_id);
        assert_eq!(family.created_at, root.created_at.with_timezone(&Utc));

        let mut malformed = token;
        malformed.family_id = Uuid::nil();
        assert_eq!(
            super::resolve_refresh_family(&db, &malformed, &test_clock)
                .await
                .unwrap_err()
                .error,
            "invalid_grant"
        );
    }
}
