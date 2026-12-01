use argon2::{
    Argon2, Params,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};

use crate::error::{AuthError, Result};

/// Maximum allowed password length in bytes to prevent CPU exhaustion DoS on Argon2.
pub const MAX_PASSWORD_LENGTH_BYTES: usize = 1024;

// Verification is driven by persisted PHC parameters, not the Argon2
// instance defaults. Bound both peak allocation and cumulative work before
// invoking the library. These are admission ceilings, not issuance targets.
const MAX_PASSWORD_HASH_LENGTH_BYTES: usize = 512;
const MAX_ARGON2_VERIFY_MEMORY_KIB: u32 = 64 * 1024;
const MAX_ARGON2_VERIFY_ITERATIONS: u32 = 6;
const MAX_ARGON2_VERIFY_LANES: u32 = 4;
const MAX_ARGON2_VERIFY_KIB_PASSES: u64 = 256 * 1024;

const fn argon2_verification_cost_allowed(memory_kib: u32, iterations: u32, lanes: u32) -> bool {
    memory_kib <= MAX_ARGON2_VERIFY_MEMORY_KIB
        && iterations <= MAX_ARGON2_VERIFY_ITERATIONS
        && lanes <= MAX_ARGON2_VERIFY_LANES
        && (memory_kib as u64) * (iterations as u64) <= MAX_ARGON2_VERIFY_KIB_PASSES
}

// A dependency update must never silently issue credentials outside the
// verifier's admission policy. Review the budget before raising the target.
const _: () = assert!(argon2_verification_cost_allowed(
    Params::DEFAULT_M_COST,
    Params::DEFAULT_T_COST,
    Params::DEFAULT_P_COST,
));

/// Absolute floor for the configurable minimum password length. Operators may
/// raise the minimum through `AuthConfig`, but it can never be configured
/// below the NIST SP 800-63B floor of 8 characters.
pub const MIN_PASSWORD_LENGTH_FLOOR_CHARS: usize = 8;

/// Default minimum password length in characters applied to new credentials.
pub const DEFAULT_MIN_PASSWORD_LENGTH_CHARS: usize = 12;

/// Upper bound for the configurable minimum password length. The minimum is a
/// length-only policy (no composition rules, per NIST SP 800-63B), and 128
/// characters leave ample room for passphrases.
pub const MAX_MIN_PASSWORD_LENGTH_CHARS: usize = 128;

/// Validate a candidate password for a *new* credential (registration,
/// password change/reset, admin provisioning, invite acceptance).
///
/// This is intentionally separate from [`hash_password`]: hashing is also used
/// for generated client secrets and legacy credentials, where rejecting input
/// would be wrong. Verification of existing passwords never applies this
/// policy either, so previously-issued shorter passwords keep working until
/// they are rotated through a policy-enforced path.
pub fn validate_password_policy(password: &str, min_length_chars: usize) -> Result<()> {
    if password.len() > MAX_PASSWORD_LENGTH_BYTES {
        return Err(AuthError::Validation(format!(
            "Password must be at most {MAX_PASSWORD_LENGTH_BYTES} bytes"
        )));
    }
    if password.trim().is_empty() {
        return Err(AuthError::Validation(
            "Password must not be empty or blank".to_string(),
        ));
    }
    let min_length_chars = min_length_chars.max(MIN_PASSWORD_LENGTH_FLOOR_CHARS);
    if password.chars().count() < min_length_chars {
        return Err(AuthError::Validation(format!(
            "Password must be at least {min_length_chars} characters"
        )));
    }
    Ok(())
}

/// Hash a password with Argon2id and a random salt.
pub fn hash_password(password: &str) -> Result<String> {
    if password.is_empty() || password.len() > MAX_PASSWORD_LENGTH_BYTES {
        return Err(AuthError::PasswordHashFailed);
    }
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|_| AuthError::PasswordHashFailed)
}

/// Parse and admit the exact PHC representation passed to the verifier.
/// No Argon2 work or cost-dependent allocation is performed here. Preserve
/// supported legacy algorithms and versions within the same resource budget.
fn parse_bounded_password_hash(password_hash: &str) -> Option<(PasswordHash, Params)> {
    if password_hash.len() > MAX_PASSWORD_HASH_LENGTH_BYTES {
        return None;
    }
    let parsed = PasswordHash::new(password_hash).ok()?;
    if !matches!(parsed.algorithm.as_str(), "argon2id" | "argon2i" | "argon2d")
        || !matches!(parsed.version, None | Some(0x10 | 0x13))
        || parsed.salt.is_none()
        || parsed.hash.is_none()
    {
        return None;
    }
    let params = Params::try_from(&parsed).ok()?;
    if !argon2_verification_cost_allowed(params.m_cost(), params.t_cost(), params.p_cost()) {
        return None;
    }
    Some((parsed, params))
}

/// Verify a password or generated client secret against a bounded Argon2 PHC hash.
/// Malformed and over-budget credentials fail closed without expensive work.
pub fn verify_password(password: &str, password_hash: &str) -> Result<bool> {
    if password.is_empty() || password.len() > MAX_PASSWORD_LENGTH_BYTES {
        return Ok(false);
    }
    let Some((parsed, _)) = parse_bounded_password_hash(password_hash) else {
        return Ok(false);
    };
    Ok(Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok())
}

/// Whether a stored password hash predates the current Argon2id parameters
/// and should be transparently rehashed at the next successful login.
///
/// Only a *weaker-than-current* hash counts: a future parameter raise then
/// upgrades every active account on its next login without a mass reset, and
/// hashes already at (or above) the target parameters are left untouched.
/// Malformed, incomplete and over-budget hashes report `true` as well.
/// They cannot pass verification or be transparently upgraded, but failed
/// login paths use this signal to run fixed-cost dummy Argon2 work.
pub fn password_hash_needs_rehash(password_hash: &str) -> bool {
    let Some((parsed, params)) = parse_bounded_password_hash(password_hash) else {
        return true;
    };
    if parsed.algorithm.as_str() != "argon2id" {
        return true;
    }
    if parsed.version != Some(0x13) {
        return true;
    }
    params.m_cost() < Params::DEFAULT_M_COST
        || params.t_cost() < Params::DEFAULT_T_COST
        || params.p_cost() < Params::DEFAULT_P_COST
}

/// Generate a cryptographically secure 256-bit refresh token (64 hex chars).
pub fn generate_refresh_token() -> Result<String> {
    tracing::debug!("Generating 256-bit cryptographically secure refresh token");
    let mut bytes = [0u8; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| AuthError::RefreshTokenGenerationFailed)?;
    Ok(hex::encode(bytes))
}

/// SHA-256 hash of a refresh token for secure storage.
pub fn hash_refresh_token(token: &str) -> String {
    tracing::debug!("Hashing refresh token with SHA-256 for secure storage");
    let token = token.trim();
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_token_256_bit_entropy() {
        let token = generate_refresh_token().expect("refresh token");
        assert_eq!(
            token.len(),
            64,
            "Refresh token must be 64 hex chars (256 bits)"
        );
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn refresh_token_unique() {
        let t1 = generate_refresh_token().expect("refresh token");
        let t2 = generate_refresh_token().expect("refresh token");
        assert_ne!(t1, t2);
    }

    #[test]
    fn refresh_token_hash_sha256() {
        let token = generate_refresh_token().expect("refresh token");
        let hash = hash_refresh_token(&token);
        assert_eq!(hash.len(), 64);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn refresh_token_hash_trims_whitespace() {
        let token = "  abcdef0123456789  ";
        assert_eq!(
            hash_refresh_token(token),
            hash_refresh_token("abcdef0123456789")
        );
    }

    #[test]
    fn password_hash_argon2() {
        let hash = hash_password("test_password_123!").unwrap();
        assert!(hash.starts_with("$argon2"));
    }

    #[test]
    fn password_verify_roundtrip() {
        let password = "SecureP@ssw0rd!";
        let hash = hash_password(password).unwrap();
        assert!(verify_password(password, &hash).unwrap());
        assert!(!verify_password("wrong_password", &hash).unwrap());
    }

    #[test]
    fn password_hash_unique_salt() {
        let h1 = hash_password("same_password").unwrap();
        let h2 = hash_password("same_password").unwrap();
        assert_ne!(
            h1, h2,
            "Same password must produce different hashes (unique salt)"
        );
    }

    #[test]
    fn password_hash_long_secret() {
        let secret = format!("sk_live_{}", "0123456789abcdef".repeat(8));
        let hash = hash_password(&secret).unwrap();
        assert!(verify_password(&secret, &hash).unwrap());
    }

    #[test]
    fn password_hash_rejects_empty_and_oversized() {
        assert!(hash_password("").is_err());
        let oversized = "a".repeat(MAX_PASSWORD_LENGTH_BYTES + 1);
        assert!(hash_password(&oversized).is_err());
        assert!(!verify_password("", "$argon2id$v=19$m=19456,t=2,p=1$fake$fake").unwrap_or(true));
        assert!(
            !verify_password(&oversized, "$argon2id$v=19$m=19456,t=2,p=1$fake$fake")
                .unwrap_or(true)
        );
    }

    #[test]
    fn password_policy_accepts_passwords_meeting_configured_minimum() {
        assert!(
            validate_password_policy("correct horse battery", DEFAULT_MIN_PASSWORD_LENGTH_CHARS)
                .is_ok()
        );
        assert!(validate_password_policy("12345678", MIN_PASSWORD_LENGTH_FLOOR_CHARS).is_ok());
    }

    #[test]
    fn password_policy_rejects_short_blank_and_oversized() {
        assert!(matches!(
            validate_password_policy("short", DEFAULT_MIN_PASSWORD_LENGTH_CHARS),
            Err(AuthError::Validation(_))
        ));
        assert!(matches!(
            validate_password_policy("            ", DEFAULT_MIN_PASSWORD_LENGTH_CHARS),
            Err(AuthError::Validation(_))
        ));
        let oversized = "a".repeat(MAX_PASSWORD_LENGTH_BYTES + 1);
        assert!(matches!(
            validate_password_policy(&oversized, DEFAULT_MIN_PASSWORD_LENGTH_CHARS),
            Err(AuthError::Validation(_))
        ));
    }

    #[test]
    fn password_policy_never_drops_below_floor() {
        // A misconfigured minimum of 0 must not weaken policy below the floor.
        assert!(validate_password_policy("1234567", 0).is_err());
        assert!(validate_password_policy("12345678", 0).is_ok());
    }

    #[test]
    fn current_argon2id_hash_needs_no_rehash() {
        let hash = hash_password("correct horse battery staple").unwrap();
        assert!(!password_hash_needs_rehash(&hash));
    }

    #[test]
    fn weak_parameter_hash_needs_rehash() {
        use argon2::{Algorithm, Version};

        let weak_params = Params::new(8, 1, 1, None).expect("weak params");
        let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, weak_params);
        let hash = argon
            .hash_password(b"correct horse battery staple")
            .expect("weak hash")
            .to_string();
        assert!(password_hash_needs_rehash(&hash));
        assert!(verify_password("correct horse battery staple", &hash).unwrap());
    }

    // Syntactically valid PHC fixtures; the dummy digest is not a credential.
    // Probe the admission boundary directly so a regression cannot allocate
    // gigabytes or execute billions of iterations in the test process.
    fn cost_fixture(memory_kib: u32, iterations: u32, lanes: u32) -> String {
        format!(
            "$argon2id$v=19$m={memory_kib},t={iterations},p={lanes}$c29tZXNhbHQ${}",
            "A".repeat(43),
        )
    }

    #[test]
    fn verification_cost_admission_covers_individual_and_combined_limits() {
        for (m, t, p) in [
            (64 * 1024, 4, 4),
            (32 * 1024, 6, 1),
            (Params::DEFAULT_M_COST, Params::DEFAULT_T_COST, Params::DEFAULT_P_COST),
        ] {
            assert!(parse_bounded_password_hash(&cost_fixture(m, t, p)).is_some());
        }

        for (m, t, p) in [
            (64 * 1024 + 1, 1, 1),
            (8, 7, 1),
            (64, 1, 5),
            (64 * 1024, 5, 1),
            (u32::MAX, 1, 1),
            (8, u32::MAX, 1),
        ] {
            let hash = cost_fixture(m, t, p);
            assert!(PasswordHash::new(&hash).is_ok(), "fixture must be valid PHC");
            assert!(parse_bounded_password_hash(&hash).is_none());
            assert!(password_hash_needs_rehash(&hash));
        }

        // Exercise the real public verifier with a small, out-of-budget
        // iteration count (not the extreme memory/CPU fixtures above).
        assert!(!verify_password("candidate", &cost_fixture(8, 7, 1)).unwrap());
    }

    #[test]
    fn incomplete_unsupported_and_oversized_phc_use_the_same_admission_gate() {
        let missing_digest = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHQ";
        let unsupported_version = cost_fixture(8, 1, 1).replace("v=19", "v=20");
        let unsupported_algorithm = cost_fixture(8, 1, 1).replace("argon2id", "other");
        let oversized = "x".repeat(MAX_PASSWORD_HASH_LENGTH_BYTES + 1);

        for hash in [missing_digest, &unsupported_version, &unsupported_algorithm, &oversized] {
            assert!(parse_bounded_password_hash(hash).is_none());
            assert!(!verify_password("candidate", hash).unwrap());
            assert!(password_hash_needs_rehash(hash));
        }
    }

    #[test]
    fn bounded_legacy_argon2_versions_remain_verifiable_and_upgradeable() {
        use argon2::{Algorithm, Version};
        for algorithm in [Algorithm::Argon2i, Algorithm::Argon2d, Algorithm::Argon2id] {
            let argon = Argon2::new(
                algorithm,
                Version::V0x10,
                Params::new(32, 1, 1, None).expect("legacy params"),
            );
            let hash = argon.hash_password(b"legacy password").unwrap().to_string();
            assert!(verify_password("legacy password", &hash).unwrap());
            assert!(!verify_password("wrong", &hash).unwrap());
            assert!(password_hash_needs_rehash(&hash));
        }
    }

    #[test]
    fn malformed_or_foreign_hash_requires_timing_equalization() {
        assert!(password_hash_needs_rehash("not-a-hash"));
        assert!(password_hash_needs_rehash(""));
    }

    #[test]
    fn password_verify_handles_malformed_hash_gracefully() {
        assert!(!verify_password("password", "not-a-valid-argon2-hash").unwrap_or(true));
        assert!(!verify_password("password", "").unwrap_or(true));
        assert!(!verify_password("password", "   ").unwrap_or(true));
    }
}
