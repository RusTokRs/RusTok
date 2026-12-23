//! OAuth credential wire admission and proof verification owned by Auth.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

use crate::error::{AuthError, Result};
use crate::{
    MAX_AUTH_JWT_BYTES, MAX_PASSWORD_LENGTH_BYTES, MAX_PRESENTED_REFRESH_TOKEN_BYTES,
    generate_refresh_token, hash_refresh_token,
};

/// Maximum base64 HTTP Basic payload for a percent-encoded UUID and secret.
pub const MAX_OAUTH_BASIC_CREDENTIAL_BYTES: usize =
    (3 * (64 + MAX_PASSWORD_LENGTH_BYTES) + 1).div_ceil(3) * 4;

pub fn is_valid_s256_challenge(challenge: &str) -> bool {
    if challenge.len() != 43
        || !challenge
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return false;
    }

    URL_SAFE_NO_PAD
        .decode(challenge)
        .is_ok_and(|digest| digest.len() == 32 && URL_SAFE_NO_PAD.encode(digest) == challenge)
}

/// RFC 7636 S256: accept only a canonical SHA-256 challenge and an
/// unreserved ASCII verifier of 43–128 bytes.
pub fn verify_pkce_s256(challenge: &str, verifier: &str) -> bool {
    if !is_valid_s256_challenge(challenge)
        || !(43..=128).contains(&verifier.len())
        || !verifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte))
    {
        return false;
    }
    let digest = Sha256::digest(verifier.as_bytes());
    let expected = URL_SAFE_NO_PAD.encode(digest);
    aws_lc_rs::constant_time::verify_slices_are_equal(expected.as_bytes(), challenge.as_bytes())
        .is_ok()
}

/// Preserve the established 32-byte, base64url authorization code format.
pub fn generate_oauth_authorization_code() -> Result<String> {
    let bytes = hex::decode(generate_refresh_token()?)
        .map_err(|_| AuthError::Internal("Invalid generated OAuth credential".into()))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Authorization codes are exact values, unlike legacy refresh input.
pub fn hash_presented_oauth_authorization_code(code: &str) -> Option<String> {
    if code.is_empty()
        || code.len() > MAX_PRESENTED_REFRESH_TOKEN_BYTES
        || code.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(hash_refresh_token(code))
}

/// Revocation accepts either access or refresh credentials without decoding
/// the token or disclosing whether it is known. No trimming or normalization.
pub fn hash_presented_oauth_revocation_token(token: &str) -> Option<String> {
    if token.is_empty()
        || token.len() > MAX_AUTH_JWT_BYTES
        || token.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(hash_refresh_token(token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_requires_canonical_s256_challenge_and_verifier() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(verify_pkce_s256(challenge, verifier));
        assert!(!verify_pkce_s256(&format!("{challenge}="), verifier));
        assert!(!verify_pkce_s256(
            &format!("{}N", &challenge[..42]),
            verifier
        ));
        assert!(!verify_pkce_s256(challenge, &format!("{verifier} ")));
        assert!(!verify_pkce_s256(challenge, &"x".repeat(129)));
    }

    #[test]
    fn opaque_code_and_revocation_admission_preserves_hashes() {
        let code = generate_oauth_authorization_code().unwrap();
        assert_eq!(code.len(), 43);
        assert_eq!(
            hash_presented_oauth_authorization_code(&code),
            Some(hash_refresh_token(&code))
        );
        for malformed in ["", " leading", "trailing ", "internal space", "control\0"] {
            assert!(hash_presented_oauth_authorization_code(malformed).is_none());
            assert!(hash_presented_oauth_revocation_token(malformed).is_none());
        }
        assert!(
            hash_presented_oauth_authorization_code(
                &"a".repeat(MAX_PRESENTED_REFRESH_TOKEN_BYTES + 1)
            )
            .is_none()
        );
        assert!(hash_presented_oauth_revocation_token(&"a".repeat(MAX_AUTH_JWT_BYTES)).is_some());
        assert!(
            hash_presented_oauth_revocation_token(&"a".repeat(MAX_AUTH_JWT_BYTES + 1)).is_none()
        );
    }
}
