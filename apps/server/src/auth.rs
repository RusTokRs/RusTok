// Re-export types from rustok-auth (these don't need error conversion).
pub use rustok_auth::{
    AuthConfig, AuthError, AuthSettingsOverrides, Claims, DEFAULT_MIN_PASSWORD_LENGTH_CHARS,
    InviteClaims, MAX_PASSWORD_LENGTH_BYTES, MIN_PASSWORD_LENGTH_FLOOR_CHARS,
    normalize_display_name, normalize_email, password_hash_needs_rehash, validate_password_policy,
};

use crate::error::{Error, Result};
use serde::Deserialize;

pub use rustok_auth::{
    BoundEmailVerificationClaims as EmailVerificationClaims,
    BoundPasswordResetClaims as PasswordResetClaims, password_reset_credential_matches,
};

// ─── Server adapter ───────────────────────────────────────────────────
// Thin wrappers that convert `rustok_auth::AuthError` to the server error bridge.
// All server code imports from `crate::auth`, never directly from `rustok_auth`.

fn parse_auth_settings(settings: Option<&serde_json::Value>) -> Result<AuthSettingsOverrides> {
    let app_settings = settings
        .map(|value| serde_json::from_value::<AppSettings>(value.clone()))
        .transpose()?;
    Ok(app_settings.and_then(|s| s.auth).unwrap_or_default())
}

/// The file source supplies all JWT keys; never build an unused startup signer.
pub(crate) fn auth_config_from_host_document(
    mac_root: String,
    access_expiration: u64,
    settings: Option<&serde_json::Value>,
    bytes: &[u8],
) -> Result<(u64, AuthConfig)> {
    rustok_auth::build_auth_config_from_document(
        mac_root,
        access_expiration,
        parse_auth_settings(settings)?,
        bytes,
    )
    .map_err(auth_err)
}

/// Fresh, complete RSA configuration for an isolated server test runtime.
/// Tests sharing one security store must clone this configuration rather
/// than generating another one for token issuance.
#[cfg(test)]
pub(crate) fn test_auth_config(mac_root: String) -> AuthConfig {
    let fixture = crate::auth_jwt_fixture::JwtKeyringFixture::generate().expect("RSA fixture");
    auth_config_from_host_document(
        mac_root,
        900,
        None,
        fixture.document(1).to_string().as_bytes(),
    )
    .expect("valid test JWT configuration")
    .1
}

// ─── Token functions ─────────────────────────────────────────────────

pub fn encode_access_token(
    config: &AuthConfig,
    user_id: uuid::Uuid,
    tenant_id: uuid::Uuid,
    role: rustok_core::UserRole,
    session_id: uuid::Uuid,
) -> Result<String> {
    rustok_auth::encode_access_token(config, user_id, tenant_id, role, session_id).map_err(auth_err)
}

#[allow(clippy::too_many_arguments)]
pub fn encode_oauth_access_token(
    config: &AuthConfig,
    app_id: uuid::Uuid,
    tenant_id: uuid::Uuid,
    role: rustok_core::UserRole,
    client_id: uuid::Uuid,
    scopes: &[String],
    grant_type: &str,
    expires_in_secs: u64,
    token_id: uuid::Uuid,
) -> Result<String> {
    rustok_auth::encode_oauth_access_token(
        config,
        rustok_auth::OauthAccessTokenInput {
            app_id,
            tenant_id,
            role,
            client_id,
            scopes,
            grant_type,
            expires_in_secs,
            token_id,
        },
    )
    .map_err(auth_err)
}

pub(crate) fn issue_oauth_access_token(
    config: &AuthConfig,
    input: rustok_auth::OauthAccessTokenInput<'_>,
    deadline: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<rustok_auth::IssuedOauthAccessToken> {
    rustok_auth::issue_oauth_access_token(config, input, deadline).map_err(auth_err)
}

pub fn decode_access_token(config: &AuthConfig, token: &str) -> Result<Claims> {
    rustok_auth::decode_access_token(config, token).map_err(auth_err)
}

// Map persisted account state to Auth's typed recovery contract. The
// credential binding, wire format and expiry ceilings belong to Auth.
fn recovery_identity(user: &crate::models::users::Model) -> rustok_auth::RecoveryIdentity<'_> {
    rustok_auth::RecoveryIdentity {
        user_id: user.id,
        tenant_id: user.tenant_id,
        recovery_revision: user.recovery_revision,
        email: &user.email,
    }
}

pub fn encode_password_reset_token(
    config: &AuthConfig,
    user: &crate::models::users::Model,
    ttl_seconds: u64,
) -> Result<String> {
    encode_password_reset_token_bounded(config, user, ttl_seconds, None)
}

pub(crate) fn encode_password_reset_token_bounded(
    config: &AuthConfig,
    user: &crate::models::users::Model,
    ttl_seconds: u64,
    deadline: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<String> {
    rustok_auth::issue_bound_password_reset_token(
        config,
        recovery_identity(user),
        &user.password_hash,
        ttl_seconds,
        deadline,
    )
    .map_err(auth_err)
}

pub fn decode_password_reset_token(
    config: &AuthConfig,
    token: &str,
) -> Result<PasswordResetClaims> {
    rustok_auth::decode_bound_password_reset_token(config, token).map_err(auth_err)
}

pub fn encode_email_verification_token(
    config: &AuthConfig,
    user: &crate::models::users::Model,
    ttl_seconds: u64,
) -> Result<String> {
    encode_email_verification_token_bounded(config, user, ttl_seconds, None)
}

pub(crate) fn encode_email_verification_token_bounded(
    config: &AuthConfig,
    user: &crate::models::users::Model,
    ttl_seconds: u64,
    deadline: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<String> {
    rustok_auth::issue_bound_email_verification_token(
        config,
        recovery_identity(user),
        ttl_seconds,
        deadline,
    )
    .map_err(auth_err)
}

pub fn decode_email_verification_token(
    config: &AuthConfig,
    token: &str,
) -> Result<EmailVerificationClaims> {
    rustok_auth::decode_bound_email_verification_token(config, token).map_err(auth_err)
}

pub fn encode_invite_token(
    config: &AuthConfig,
    tenant_id: uuid::Uuid,
    email: &str,
    role: rustok_core::UserRole,
    custom_role_slug: Option<String>,
    ttl_seconds: u64,
) -> Result<String> {
    rustok_auth::encode_invite_token(
        config,
        tenant_id,
        email,
        role,
        custom_role_slug,
        ttl_seconds,
    )
    .map_err(auth_err)
}

pub fn decode_invite_token(config: &AuthConfig, token: &str) -> Result<InviteClaims> {
    rustok_auth::decode_invite_token(config, token).map_err(auth_err)
}

// ─── Credential functions ────────────────────────────────────────────

pub fn hash_password(password: &str) -> Result<String> {
    rustok_auth::hash_password(password).map_err(auth_err)
}

pub async fn hash_password_async(password: String) -> Result<String> {
    rustok_auth::hash_password_async(password)
        .await
        .map_err(auth_err)
}

pub fn verify_password(password: &str, password_hash: &str) -> Result<bool> {
    rustok_auth::verify_password(password, password_hash).map_err(auth_err)
}

pub async fn verify_password_async(password: String, password_hash: String) -> Result<bool> {
    rustok_auth::verify_password_async(password, password_hash)
        .await
        .map_err(auth_err)
}

pub fn generate_refresh_token() -> Result<String> {
    rustok_auth::generate_refresh_token().map_err(auth_err)
}

pub fn hash_refresh_token(token: &str) -> String {
    rustok_auth::hash_refresh_token(token)
}

pub fn dummy_password_hash() -> Result<String> {
    rustok_auth::dummy_password_hash().map_err(auth_err)
}

pub async fn dummy_password_hash_async() -> Result<String> {
    rustok_auth::dummy_password_hash_async()
        .await
        .map_err(auth_err)
}

pub async fn mask_auth_lookup_timing() -> Result<()> {
    rustok_auth::mask_auth_lookup_timing()
        .await
        .map_err(auth_err)
}

// ─── Error conversion ────────────────────────────────────────────────

const CREDENTIAL_WORK_UNAVAILABLE_CODE: &str = "auth_credential_work_unavailable";

pub(crate) fn is_credential_work_unavailable(error: &Error) -> bool {
    matches!(error, Error::Http(error)
        if error.status == axum::http::StatusCode::SERVICE_UNAVAILABLE
            && error.code == CREDENTIAL_WORK_UNAVAILABLE_CODE)
}

/// Convert `AuthError` to the server error bridge.
pub fn auth_err(err: AuthError) -> Error {
    match err {
        AuthError::InvalidCredentials | AuthError::InvalidAccessToken => {
            Error::Unauthorized(err.to_string())
        }
        AuthError::InvalidResetToken
        | AuthError::InvalidVerificationToken
        | AuthError::InvalidInviteToken => Error::Unauthorized(err.to_string()),
        AuthError::Validation(message) => Error::Validation(message),
        AuthError::CredentialWorkUnavailable => rustok_web::HttpError::service_unavailable(
            CREDENTIAL_WORK_UNAVAILABLE_CODE,
            "Credential processing is temporarily unavailable",
        )
        .with_retry_after(1)
        .into(),
        AuthError::TokenEncodingFailed
        | AuthError::PasswordHashFailed
        | AuthError::RefreshTokenGenerationFailed => Error::Message(format!("auth error: {err}")),
        AuthError::Internal(ref message) => {
            Error::Message(format!("auth internal error: {message}"))
        }
    }
}

#[derive(Debug, Deserialize)]
struct AppSettings {
    #[serde(default)]
    auth: Option<AuthSettingsOverrides>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_auth::{AuthMacPurpose, auth_purpose_mac, is_canonical_auth_mac_tag};
    // Historical wire fixture, deliberately independent of the owner.
    const TOKEN_SUBJECT_SEPARATOR: char = '\u{001f}';

    #[test]
    fn credential_overload_is_not_an_authentication_failure() {
        let error = auth_err(AuthError::CredentialWorkUnavailable);
        assert!(is_credential_work_unavailable(&error));
        assert!(!is_credential_work_unavailable(&auth_err(
            AuthError::InvalidCredentials
        )));
    }

    fn mac_root() -> String {
        "test-secret-key-for-unit-tests-only-32bytes!".to_string()
    }

    #[tokio::test]
    async fn public_lookup_timing_mask_reuses_the_dummy_password_hash() {
        let first = dummy_password_hash_async().await.expect("dummy hash");
        let second = dummy_password_hash_async()
            .await
            .expect("cached dummy hash");
        assert_eq!(first, second);
        mask_auth_lookup_timing()
            .await
            .expect("dummy verification should complete");
    }

    #[test]
    fn auth_config_from_complete_rsa_document_preserves_host_policy() {
        let fixture = crate::auth_jwt_fixture::JwtKeyringFixture::generate().unwrap();
        let (generation, config) = auth_config_from_host_document(
            mac_root(),
            900,
            None,
            fixture.document(7).to_string().as_bytes(),
        )
        .expect("auth config");

        assert_eq!(generation, 7);
        assert_eq!(config.access_expiration(), 900);
        assert_eq!(config.refresh_expiration(), 60 * 60 * 24 * 30);
    }

    #[test]
    fn auth_config_rejects_malformed_nested_auth_settings() {
        let settings = serde_json::json!({
            "auth": {
                "algorithm": "RS999"
            }
        });
        let fixture = crate::auth_jwt_fixture::JwtKeyringFixture::generate().unwrap();
        let document = fixture.document(1).to_string();

        let result =
            auth_config_from_host_document(mac_root(), 900, Some(&settings), document.as_bytes());

        assert!(matches!(result, Err(crate::error::Error::Json(_))));
    }

    #[test]
    fn auth_config_rejects_startup_algorithm_overrides_with_file_source() {
        let settings = serde_json::json!({
            "auth": {
                "algorithm": "RS256"
            }
        });
        let fixture = crate::auth_jwt_fixture::JwtKeyringFixture::generate().unwrap();
        let document = fixture.document(1).to_string();

        let result =
            auth_config_from_host_document(mac_root(), 900, Some(&settings), document.as_bytes());

        assert!(result.is_err());
    }

    #[test]
    fn dummy_login_hash_is_valid_and_reuses_one_initialized_value() {
        let first = dummy_password_hash().expect("dummy hash");
        let second = dummy_password_hash().expect("cached dummy hash");
        assert_eq!(first, second);
        assert!(
            verify_password("rustok-timing-equalization-dummy", &first)
                .expect("dummy hash should be verifiable")
        );
    }

    fn rsa_test_config(root: String, document: &serde_json::Value) -> AuthConfig {
        auth_config_from_host_document(root, 900, None, document.to_string().as_bytes())
            .expect("complete RSA test keyring")
            .1
    }

    #[test]
    fn password_reset_token_is_bound_to_credential_state() {
        let fixture = crate::auth_jwt_fixture::JwtKeyringFixture::generate().unwrap();
        let config = rsa_test_config(mac_root(), &fixture.document(1));
        let tenant_id = uuid::Uuid::new_v4();
        let mut user =
            crate::models::users::Model::default_service_user(uuid::Uuid::new_v4(), tenant_id);
        user.email = " User@Example.com ".to_string();
        user.password_hash = "old-password-hash".to_string();
        user.recovery_revision = 7;
        let token = encode_password_reset_token(&config, &user, 900).expect("encode reset token");
        let claims = decode_password_reset_token(&config, &token).expect("decode reset token");

        assert_eq!(claims.sub, "user@example.com");
        assert_eq!(claims.tenant_id, tenant_id);
        assert_eq!(claims.user_id, user.id);
        assert_eq!(claims.recovery_revision, 7);
        let cap = chrono::Utc::now() + chrono::Duration::seconds(60);
        let bounded = encode_password_reset_token_bounded(&config, &user, 900, Some(cap)).unwrap();
        let bounded_claims = decode_password_reset_token(&config, &bounded).unwrap();
        assert_eq!(bounded_claims.expires_at.timestamp(), cap.timestamp());
        assert_eq!(bounded_claims.recovery_revision, 7);
        assert_eq!(bounded_claims.user_id, user.id);
        assert!(is_canonical_auth_mac_tag(&claims.credential_fingerprint));
        assert!(password_reset_credential_matches(
            &config,
            "old-password-hash",
            &claims.credential_fingerprint,
        ));
        assert!(!password_reset_credential_matches(
            &config,
            "new-password-hash",
            &claims.credential_fingerprint,
        ));
    }

    #[test]
    fn reset_binding_rejects_legacy_and_different_secrets() {
        let fixture = crate::auth_jwt_fixture::JwtKeyringFixture::generate().unwrap();
        let document = fixture.document(1);
        let config = rsa_test_config(mac_root(), &document);
        let tag = hex::encode(
            auth_purpose_mac(&config, AuthMacPurpose::PasswordResetCredential, b"hash").unwrap(),
        );
        assert!(password_reset_credential_matches(&config, "hash", &tag));
        assert!(!password_reset_credential_matches(
            &config,
            "hash",
            &format!("v2:{tag}")
        ));
        assert!(!password_reset_credential_matches(
            &config,
            "hash",
            &tag[2..]
        ));
        let tenant = uuid::Uuid::new_v4();
        let user_id = uuid::Uuid::new_v4();
        for invalid in [
            format!("v2:{tag}"),
            tag.to_uppercase(),
            tag[2..].to_string(),
        ] {
            let subject = format!(
                "{user_id}{TOKEN_SUBJECT_SEPARATOR}0{TOKEN_SUBJECT_SEPARATOR}user@example.com{TOKEN_SUBJECT_SEPARATOR}{invalid}"
            );
            let token =
                rustok_auth::encode_password_reset_token(&config, tenant, &subject, 900).unwrap();
            assert!(decode_password_reset_token(&config, &token).is_err());
        }
        let legacy = format!("user@example.com{TOKEN_SUBJECT_SEPARATOR}{tag}");
        let legacy =
            rustok_auth::encode_password_reset_token(&config, tenant, &legacy, 900).unwrap();
        assert!(decode_password_reset_token(&config, &legacy).is_err());
        for revision in ["-1", "+1", "01", "9223372036854775808"] {
            let subject = format!(
                "{user_id}{TOKEN_SUBJECT_SEPARATOR}{revision}{TOKEN_SUBJECT_SEPARATOR}user@example.com{TOKEN_SUBJECT_SEPARATOR}{tag}"
            );
            let token =
                rustok_auth::encode_password_reset_token(&config, tenant, &subject, 900).unwrap();
            assert!(decode_password_reset_token(&config, &token).is_err());
        }
        let other = rsa_test_config(
            "another-secret-at-least-thirty-two-bytes".to_string(),
            &document,
        );
        assert!(!password_reset_credential_matches(&other, "hash", &tag));
        assert!(
            auth_config_from_host_document(
                "short".to_string(),
                900,
                None,
                document.to_string().as_bytes(),
            )
            .is_err(),
            "a weak MAC root must fail during Auth preparation",
        );
    }

    #[test]
    fn email_verification_token_is_bound_to_user_id() {
        let fixture = crate::auth_jwt_fixture::JwtKeyringFixture::generate().unwrap();
        let config = rsa_test_config(mac_root(), &fixture.document(1));
        let tenant_id = uuid::Uuid::new_v4();
        let user_id = uuid::Uuid::new_v4();
        let mut user = crate::models::users::Model::default_service_user(user_id, tenant_id);
        user.email = " User@Example.com ".to_string();
        user.recovery_revision = 9;
        let token = encode_email_verification_token(&config, &user, 900)
            .expect("encode verification token");
        let claims =
            decode_email_verification_token(&config, &token).expect("decode verification token");

        assert_eq!(claims.tenant_id, tenant_id);
        assert_eq!(claims.user_id, user_id);
        assert_eq!(claims.recovery_revision, 9);
        assert_eq!(claims.sub, "user@example.com");
        let legacy = format!("{user_id}{TOKEN_SUBJECT_SEPARATOR}user@example.com");
        let legacy =
            rustok_auth::encode_email_verification_token(&config, tenant_id, &legacy, 900).unwrap();
        assert!(decode_email_verification_token(&config, &legacy).is_err());
    }
}
