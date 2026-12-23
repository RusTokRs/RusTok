//! Purpose-separated host authentication proofs. JWT key rotation does not
//! change the host MAC root or invalidate credential-bound proofs.
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::config::{AuthConfig, mac_root_is_valid};
use crate::error::{AuthError, Result};

/// Closed list: callers cannot supply arbitrary key derivation labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMacPurpose {
    OAuthConsentCsrf,
    PasswordResetCredential,
    SessionRefreshRetry,
    OAuthRefreshRetry,
}

impl AuthMacPurpose {
    fn label(self) -> &'static [u8] {
        match self {
            Self::OAuthConsentCsrf => b"oauth-consent-csrf",
            Self::PasswordResetCredential => b"password-reset-credential",
            Self::SessionRefreshRetry => b"session-refresh-retry",
            Self::OAuthRefreshRetry => b"oauth-refresh-retry",
        }
    }
}

fn derive_key(config: &AuthConfig, purpose: AuthMacPurpose) -> Result<[u8; 32]> {
    if !mac_root_is_valid(config.secret()) {
        return Err(AuthError::Internal(
            "Invalid independent Auth MAC root".to_string(),
        ));
    }
    let hkdf = Hkdf::<Sha256>::new(Some(b"rustok/auth/host-mac"), config.secret().as_bytes());
    let mut key = [0_u8; 32];
    hkdf.expand(purpose.label(), &mut key)
        .map_err(|_| AuthError::Internal("Auth MAC key derivation failed".to_string()))?;
    Ok(key)
}

fn hmac_sha256(key: &[u8], payload: &[u8]) -> Result<[u8; 32]> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key)
        .map_err(|_| AuthError::Internal("Auth MAC initialization failed".to_string()))?;
    mac.update(payload);
    let bytes = mac.finalize().into_bytes();
    let mut tag = [0_u8; 32];
    tag.copy_from_slice(&bytes);
    Ok(tag)
}

/// Canonical lowercase hexadecimal representation of a full SHA-256 MAC.
/// Validate the fixed-size wire representation before comparing a proof.
pub fn is_canonical_auth_mac_tag(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Compute a purpose-scoped proof without exposing the derived key.
/// Verification must use a constant-time comparison.
pub fn auth_purpose_mac(
    config: &AuthConfig,
    purpose: AuthMacPurpose,
    payload: &[u8],
) -> Result<[u8; 32]> {
    let key = derive_key(config, purpose)?;
    hmac_sha256(&key, payload)
}

/// Verify a fixed-size canonical purpose MAC without exposing derived key
/// material or comparing attacker-controlled tags with ordinary equality.
pub fn verify_auth_purpose_mac(
    config: &AuthConfig,
    purpose: AuthMacPurpose,
    payload: &[u8],
    tag: &str,
) -> bool {
    if !is_canonical_auth_mac_tag(tag) {
        return false;
    }
    let mut expected = [0u8; 32];
    if hex::decode_to_slice(tag, &mut expected).is_err() {
        return false;
    }
    let Ok(key) = derive_key(config, purpose) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(&key) else {
        return false;
    };
    mac.update(payload);
    mac.verify_slice(&expected).is_ok()
}

/// A secret, client-generated 256-bit operation key, not a public request ID.
/// Never log its value. Clients retain the same key only for an ambiguous
/// outcome of the same refresh attempt.
pub const REFRESH_RETRY_KEY_HEADER: &str = "x-rustok-refresh-retry-key";
pub const EXPECTED_SESSION_ID_HEADER: &str = "x-rustok-expected-session-id";

/// An optional consistency precondition, never a credential. Reject duplicates
/// and noncanonical UUID spellings instead of silently dropping the fence.
pub fn parse_expected_session_id<'a>(
    values: impl IntoIterator<Item = &'a [u8]>,
) -> Result<Option<uuid::Uuid>> {
    let invalid = || AuthError::Validation("Invalid expected session identity".into());
    let mut values = values.into_iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(invalid());
    }
    let value = std::str::from_utf8(value).map_err(|_| invalid())?;
    let id = uuid::Uuid::parse_str(value).map_err(|_| invalid())?;
    if id.is_nil() || id.hyphenated().to_string() != value {
        return Err(invalid());
    }
    Ok(Some(id))
}

#[derive(Clone)]
pub struct AuthRefreshRetryKey([u8; 32]);

impl AuthRefreshRetryKey {
    /// Shared singleton-header admission for REST and GraphQL.
    pub fn from_header_values<'a>(
        mut values: impl Iterator<Item = &'a [u8]>,
    ) -> Result<Option<Self>> {
        let Some(raw) = values.next() else {
            return Ok(None);
        };
        let invalid = || AuthError::Validation("Invalid refresh retry key".to_string());
        if values.next().is_some() {
            return Err(invalid());
        }
        let value = std::str::from_utf8(raw).map_err(|_| invalid())?;
        if !is_canonical_auth_mac_tag(value) {
            return Err(invalid());
        }
        let mut key = [0_u8; 32];
        hex::decode_to_slice(value, &mut key).map_err(|_| invalid())?;
        if key == [0_u8; 32] {
            return Err(invalid());
        }
        Ok(Some(Self(key)))
    }

    /// Deterministically derive one opaque candidate for this operation and
    /// session. The host MUST compare its digest with the authoritative
    /// session and history under lock before returning or persisting it.
    /// No credential or operation key is stored in recoverable form.
    pub fn derive_token(
        &self,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        session_id: uuid::Uuid,
    ) -> Result<String> {
        if tenant_id.is_nil() || session_id.is_nil() {
            return Err(AuthError::Internal(
                "Invalid refresh session identity".to_string(),
            ));
        }
        let mut payload = [0_u8; 64];
        payload[..16].copy_from_slice(tenant_id.as_bytes());
        payload[16..32].copy_from_slice(session_id.as_bytes());
        payload[32..].copy_from_slice(&self.0);
        Ok(hex::encode(auth_purpose_mac(
            config,
            AuthMacPurpose::SessionRefreshRetry,
            &payload,
        )?))
    }

    /// Bind the proof to one predecessor, not just a client or family.
    /// The host must compare the resulting digest with durable lineage.
    pub fn derive_oauth_token(
        &self,
        config: &AuthConfig,
        tenant_id: uuid::Uuid,
        app_id: uuid::Uuid,
        family_id: uuid::Uuid,
        predecessor_id: uuid::Uuid,
    ) -> Result<String> {
        let ids = [tenant_id, app_id, family_id, predecessor_id];
        if ids.iter().any(|id| id.is_nil()) {
            return Err(AuthError::Internal("Invalid OAuth refresh identity".into()));
        }
        let mut payload = [0_u8; 96];
        for (index, id) in ids.iter().enumerate() {
            payload[index * 16..(index + 1) * 16].copy_from_slice(id.as_bytes());
        }
        payload[64..].copy_from_slice(&self.0);
        Ok(hex::encode(auth_purpose_mac(
            config,
            AuthMacPurpose::OAuthRefreshRetry,
            &payload,
        )?))
    }
}

/// The cookie endpoint owns this independent seed. Never log or serialize the
/// envelope in JSON. One HttpOnly cookie carries both secrets atomically.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthRefreshCookie {
    token: String,
    seed: String,
}

impl std::fmt::Debug for AuthRefreshCookie {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AuthRefreshCookie(<redacted>)")
    }
}

impl AuthRefreshCookie {
    fn valid_secret(value: &str) -> bool {
        crate::credentials::is_canonical_opaque_credential(value)
    }

    pub fn generate_seed() -> Result<String> {
        let seed = crate::credentials::generate_refresh_token()?;
        if !Self::valid_secret(&seed) {
            return Err(AuthError::RefreshTokenGenerationFailed);
        }
        Ok(seed)
    }

    pub fn new(token: &str, seed: String) -> Result<Self> {
        if !Self::valid_secret(token) || !Self::valid_secret(&seed) {
            return Err(AuthError::Validation("Invalid session cookie".into()));
        }
        Ok(Self {
            token: token.into(),
            seed,
        })
    }

    pub fn parse(value: &str) -> Result<Self> {
        let (token, seed) = value
            .split_once('.')
            .ok_or_else(|| AuthError::Validation("Invalid session cookie".into()))?;
        Self::new(token, seed.into())
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn cookie_value(&self) -> String {
        format!("{}.{}", self.token, self.seed)
    }

    pub fn rotated(&self, token: &str) -> Result<Self> {
        Self::new(token, self.seed.clone())
    }

    /// Each generation and tenant has a distinct operation proof. The bare
    /// bearer alone cannot reproduce the key.
    pub fn retry_key(&self, tenant_id: uuid::Uuid) -> Result<AuthRefreshRetryKey> {
        if tenant_id.is_nil() {
            return Err(AuthError::Internal(
                "Invalid refresh tenant identity".into(),
            ));
        }
        let seed = hex::decode(&self.seed)
            .map_err(|_| AuthError::Internal("Invalid cookie retry seed".into()))?;
        let mut payload = b"rustok/auth/cookie-refresh-retry\0".to_vec();
        payload.extend_from_slice(tenant_id.as_bytes());
        payload.extend_from_slice(self.token.as_bytes());
        let key = hmac_sha256(&seed, &payload)?;
        if key == [0; 32] {
            return Err(AuthError::Internal("Invalid cookie retry key".into()));
        }
        Ok(AuthRefreshRetryKey(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_envelope_is_canonical_redacted_and_generation_bound() {
        let token = "a1".repeat(32);
        let seed = "b2".repeat(32);
        let cookie = AuthRefreshCookie::new(&token, seed.clone()).unwrap();
        assert_eq!(
            AuthRefreshCookie::parse(&cookie.cookie_value()).unwrap(),
            cookie
        );
        let debug = format!("{cookie:?}");
        assert!(!debug.contains(&token) && !debug.contains(&seed));
        let tenant = uuid::Uuid::new_v4();
        let proof = cookie.retry_key(tenant).unwrap().0;
        assert_eq!(
            proof,
            AuthRefreshCookie::parse(&cookie.cookie_value())
                .unwrap()
                .retry_key(tenant)
                .unwrap()
                .0
        );
        assert_ne!(
            proof,
            cookie
                .rotated(&"c3".repeat(32))
                .unwrap()
                .retry_key(tenant)
                .unwrap()
                .0
        );
        assert_ne!(proof, cookie.retry_key(uuid::Uuid::new_v4()).unwrap().0);
        assert_ne!(
            proof,
            AuthRefreshCookie::new(&token, "d4".repeat(32))
                .unwrap()
                .retry_key(tenant)
                .unwrap()
                .0
        );
        assert!(cookie.retry_key(uuid::Uuid::nil()).is_err());
        for malformed in [
            token.clone(),
            format!("{token}.{}", "0".repeat(64)),
            format!("{token}.{seed}.extra"),
            format!("{}.{}", "A1".repeat(32), seed),
            String::new(),
        ] {
            assert!(AuthRefreshCookie::parse(&malformed).is_err());
        }
        assert_ne!(
            AuthRefreshCookie::generate_seed().unwrap(),
            AuthRefreshCookie::generate_seed().unwrap()
        );
    }

    #[test]
    fn hmac_matches_rfc_4231_sha256_vector() {
        let tag = hmac_sha256(&[0x0b; 20], b"Hi There").unwrap();
        assert_eq!(
            hex::encode(tag),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn host_mac_keys_are_stable_and_purpose_separated() {
        let fixture = rustok_test_utils::jwt::JwtKeyringFixture::generate().unwrap();
        let config = crate::build_auth_config_from_document(
            "test-secret-at-least-thirty-two-bytes".to_string(),
            900,
            Default::default(),
            fixture.document(1).to_string().as_bytes(),
        )
        .unwrap()
        .1;
        let csrf = AuthMacPurpose::OAuthConsentCsrf;
        let reset = AuthMacPurpose::PasswordResetCredential;
        assert_ne!(
            derive_key(&config, csrf).unwrap(),
            derive_key(&config, reset).unwrap()
        );
        let payload = b"same payload";
        let tag = auth_purpose_mac(&config, csrf, payload).unwrap();
        assert_eq!(
            tag,
            auth_purpose_mac(&config.clone(), csrf, payload).unwrap()
        );
        assert_ne!(tag, auth_purpose_mac(&config, reset, payload).unwrap());
        assert_ne!(
            tag,
            auth_purpose_mac(&config, csrf, b"other payload").unwrap()
        );
        assert_ne!(
            tag,
            hmac_sha256(config.secret().as_bytes(), payload).unwrap()
        );
    }

    #[test]
    fn expected_session_header_is_singleton_non_nil_and_canonical() {
        let id = uuid::Uuid::new_v4();
        let wire = id.to_string();
        assert_eq!(parse_expected_session_id(std::iter::empty()).unwrap(), None);
        assert_eq!(
            parse_expected_session_id([wire.as_bytes()]).unwrap(),
            Some(id)
        );
        assert!(parse_expected_session_id([wire.as_bytes(), wire.as_bytes()]).is_err());
        for invalid in [
            String::new(),
            uuid::Uuid::nil().to_string(),
            id.simple().to_string(),
            format!(" {wire}"),
            "AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA".into(),
        ] {
            assert!(parse_expected_session_id([invalid.as_bytes()]).is_err());
        }
    }

    #[test]
    fn refresh_retry_key_is_singleton_and_canonical() {
        let key = "ab".repeat(32);
        assert!(
            AuthRefreshRetryKey::from_header_values(std::iter::empty())
                .unwrap()
                .is_none()
        );
        assert!(
            AuthRefreshRetryKey::from_header_values([key.as_bytes()].into_iter())
                .unwrap()
                .is_some()
        );
        assert!(
            AuthRefreshRetryKey::from_header_values([key.as_bytes(), key.as_bytes()].into_iter())
                .is_err()
        );
        for invalid in [
            "".to_string(),
            "00".repeat(32),
            "AB".repeat(32),
            "a".repeat(63),
            format!(" {key}"),
        ] {
            assert!(
                AuthRefreshRetryKey::from_header_values([invalid.as_bytes()].into_iter()).is_err()
            );
        }
    }

    #[test]
    fn refresh_retry_derivation_is_stable_and_session_scoped() {
        let fixture = rustok_test_utils::jwt::JwtKeyringFixture::generate().unwrap();
        let config = crate::build_auth_config_from_document(
            "test-secret-at-least-thirty-two-bytes".to_string(),
            900,
            Default::default(),
            fixture.document(1).to_string().as_bytes(),
        )
        .unwrap()
        .1;
        let raw = "ab".repeat(32);
        let key = AuthRefreshRetryKey::from_header_values([raw.as_bytes()].into_iter())
            .unwrap()
            .unwrap();
        let tenant = uuid::Uuid::new_v4();
        let session = uuid::Uuid::new_v4();
        let first = key.derive_token(&config, tenant, session).unwrap();
        assert!(is_canonical_auth_mac_tag(&first));
        assert_eq!(
            first,
            key.derive_token(&config.clone(), tenant, session).unwrap()
        );
        assert_ne!(
            first,
            key.derive_token(&config, uuid::Uuid::new_v4(), session)
                .unwrap()
        );
        assert_ne!(
            first,
            key.derive_token(&config, tenant, uuid::Uuid::new_v4())
                .unwrap()
        );
        let app = uuid::Uuid::new_v4();
        let predecessor = uuid::Uuid::new_v4();
        let oauth = key
            .derive_oauth_token(&config, tenant, app, session, predecessor)
            .unwrap();
        assert!(is_canonical_auth_mac_tag(&oauth));
        assert_ne!(first, oauth);
        assert_eq!(
            oauth,
            key.derive_oauth_token(&config.clone(), tenant, app, session, predecessor)
                .unwrap()
        );
        for ids in [
            [uuid::Uuid::new_v4(), app, session, predecessor],
            [tenant, uuid::Uuid::new_v4(), session, predecessor],
            [tenant, app, uuid::Uuid::new_v4(), predecessor],
            [tenant, app, session, uuid::Uuid::new_v4()],
        ] {
            assert_ne!(
                oauth,
                key.derive_oauth_token(&config, ids[0], ids[1], ids[2], ids[3])
                    .unwrap()
            );
        }
        let wrong = "ac".repeat(32);
        let wrong = AuthRefreshRetryKey::from_header_values([wrong.as_bytes()].into_iter())
            .unwrap()
            .unwrap();
        assert_ne!(
            oauth,
            wrong
                .derive_oauth_token(&config, tenant, app, session, predecessor)
                .unwrap()
        );
        assert!(
            key.derive_oauth_token(&config, tenant, app, session, uuid::Uuid::nil())
                .is_err()
        );
    }

    #[test]
    fn mac_tag_requires_full_lowercase_hex() {
        assert!(is_canonical_auth_mac_tag(&"a0".repeat(32)));
        for invalid in [
            "",
            "aa",
            &"A0".repeat(32),
            &"g0".repeat(32),
            &"a0".repeat(33),
        ] {
            assert!(!is_canonical_auth_mac_tag(invalid));
        }
    }

    #[test]
    fn invalid_root_fails_closed_for_every_mac_purpose() {
        let fixture = rustok_test_utils::jwt::JwtKeyringFixture::generate().unwrap();
        let pair = rustok_test_utils::jwt::RsaKeyPairFixture::generate().unwrap();
        for root in ["short", pair.public_pem(), pair.private_pem()] {
            let config = AuthConfig::from_test_document_unvalidated(
                root.to_string(),
                fixture.document(1).to_string().as_bytes(),
            );
            for purpose in [
                AuthMacPurpose::OAuthConsentCsrf,
                AuthMacPurpose::PasswordResetCredential,
                AuthMacPurpose::SessionRefreshRetry,
                AuthMacPurpose::OAuthRefreshRetry,
            ] {
                assert!(auth_purpose_mac(&config, purpose, b"payload").is_err());
            }
        }
    }
}
