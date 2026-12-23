use argon2::{
    Argon2, Params,
    password_hash::{
        PasswordHasher, PasswordVerifier,
        phc::{PasswordHash, Salt},
    },
};
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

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

// Worst-case Argon2 memory is 4 × 64 MiB per process, excluding allocator
// and runtime overhead. The wait queue is separate from the blocking pool.
const MAX_RUNNING_CREDENTIAL_JOBS: usize = 4;
const MAX_WAITING_CREDENTIAL_JOBS: usize = 32;
const CREDENTIAL_ADMISSION_TIMEOUT: Duration = Duration::from_secs(2);

struct CredentialWorkBudget {
    running: Arc<Semaphore>,
    waiting: Semaphore,
    wait_timeout: Duration,
}

impl CredentialWorkBudget {
    fn new(running: usize, waiting: usize, wait_timeout: Duration) -> Self {
        Self {
            running: Arc::new(Semaphore::new(running)),
            waiting: Semaphore::new(waiting),
            wait_timeout,
        }
    }

    fn try_reserve(&self) -> Result<OwnedSemaphorePermit> {
        Arc::clone(&self.running)
            .try_acquire_owned()
            .map_err(|_| AuthError::CredentialWorkUnavailable)
    }

    async fn reserve(&self) -> Result<OwnedSemaphorePermit> {
        if let Ok(permit) = self.try_reserve() {
            return Ok(permit);
        }
        let _waiting = self
            .waiting
            .try_acquire()
            .map_err(|_| AuthError::CredentialWorkUnavailable)?;
        let deadline = tokio::time::Instant::now() + self.wait_timeout;
        let permit = tokio::time::timeout_at(deadline, Arc::clone(&self.running).acquire_owned())
            .await
            .map_err(|_| AuthError::CredentialWorkUnavailable)?
            .map_err(|_| AuthError::CredentialWorkUnavailable)?;
        // A ready acquisition can win over the timeout after a delayed poll.
        // Do not admit work at or beyond the original queue deadline.
        if tokio::time::Instant::now() >= deadline {
            return Err(AuthError::CredentialWorkUnavailable);
        }
        Ok(permit)
    }

    async fn run<T, F>(&self, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        let permit = self.reserve().await?;
        // The blocking closure owns admission, not its awaiting request.
        // Dropping or aborting the request cannot free a running job's slot.
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work()
        })
        .await
        .map_err(|_| AuthError::Internal("Credential work did not complete".into()))?
    }
}

static CREDENTIAL_WORK: LazyLock<CredentialWorkBudget> = LazyLock::new(|| {
    CredentialWorkBudget::new(
        MAX_RUNNING_CREDENTIAL_JOBS,
        MAX_WAITING_CREDENTIAL_JOBS,
        CREDENTIAL_ADMISSION_TIMEOUT,
    )
});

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

/// Hash a password with Argon2id and a random salt. Synchronous callers
/// share the process budget but never wait for admission on their thread.
pub fn hash_password(password: &str) -> Result<String> {
    if password.is_empty() || password.len() > MAX_PASSWORD_LENGTH_BYTES {
        return Err(AuthError::PasswordHashFailed);
    }
    let _permit = CREDENTIAL_WORK.try_reserve()?;
    hash_password_admitted(password)
}

/// Hash on the blocking pool after bounded asynchronous admission.
pub async fn hash_password_async(password: String) -> Result<String> {
    if password.is_empty() || password.len() > MAX_PASSWORD_LENGTH_BYTES {
        return Err(AuthError::PasswordHashFailed);
    }
    CREDENTIAL_WORK
        .run(move || hash_password_admitted(&password))
        .await
}

fn hash_password_admitted(password: &str) -> Result<String> {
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
    if !matches!(
        parsed.algorithm.as_str(),
        "argon2id" | "argon2i" | "argon2d"
    ) || !matches!(parsed.version, None | Some(0x10 | 0x13))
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
    let _permit = CREDENTIAL_WORK.try_reserve()?;
    Ok(verify_password_admitted(password, &parsed))
}

/// Verify on the blocking pool after bounded asynchronous admission. Reject
/// incomplete or excessive inputs before allocating a queue or worker slot.
pub async fn verify_password_async(password: String, password_hash: String) -> Result<bool> {
    if password.is_empty()
        || password.len() > MAX_PASSWORD_LENGTH_BYTES
        || parse_bounded_password_hash(&password_hash).is_none()
    {
        return Ok(false);
    }
    CREDENTIAL_WORK
        .run(move || {
            // The owned PHC is unchanged since admission; reparse inside the
            // closure rather than carrying a borrowed representation across it.
            let Some((parsed, _)) = parse_bounded_password_hash(&password_hash) else {
                return Ok(false);
            };
            Ok(verify_password_admitted(&password, &parsed))
        })
        .await
}

fn verify_password_admitted(password: &str, parsed: &PasswordHash) -> bool {
    Argon2::default()
        .verify_password(password.as_bytes(), parsed)
        .is_ok()
}

/// Whether a stored password hash predates the current Argon2id parameters
/// and should be transparently rehashed at the next successful login.
///
/// A weaker-than-current cost, salt or digest length triggers an upgrade at
/// the next successful login without a mass reset. Hashes already at (or
/// above) all target parameters are left untouched.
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
        || params
            .output_len()
            .is_none_or(|len| len < Params::DEFAULT_OUTPUT_LEN)
        || parsed
            .salt
            .as_ref()
            .is_none_or(|salt| salt.len() < Salt::RECOMMENDED_LENGTH)
}

/// Generate a cryptographically secure 256-bit refresh token (64 hex chars).
pub fn generate_refresh_token() -> Result<String> {
    tracing::debug!("Generating 256-bit cryptographically secure refresh token");
    let mut bytes = [0u8; 32];
    OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| AuthError::RefreshTokenGenerationFailed)?;
    if bytes == [0; 32] {
        return Err(AuthError::RefreshTokenGenerationFailed);
    }
    Ok(hex::encode(bytes))
}

/// All newly generated opaque refresh and mailbox challenge values are
/// nonzero 256-bit lowercase hexadecimal secrets.
pub fn is_canonical_opaque_credential(value: &str) -> bool {
    crate::is_canonical_auth_mac_tag(value) && value.bytes().any(|byte| byte != b'0')
}

/// Bound untrusted legacy refresh values before hashing. Newly issued values
/// use the canonical format; legacy opaque values retain trim+hash semantics.
pub const MAX_PRESENTED_REFRESH_TOKEN_BYTES: usize = 1024;

pub fn hash_presented_refresh_token(token: &str) -> Option<String> {
    if token.len() > MAX_PRESENTED_REFRESH_TOKEN_BYTES {
        return None;
    }
    let token = token.trim();
    if token.is_empty() || token.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    Some(hash_refresh_token(token))
}

/// SHA-256 hash of a refresh token for secure storage.
pub fn hash_refresh_token(token: &str) -> String {
    tracing::debug!("Hashing refresh token with SHA-256 for secure storage");
    let token = token.trim();
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

const DUMMY_PASSWORD_VALUE: &str = "rustok-timing-equalization-dummy";

static DUMMY_PASSWORD_HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// A valid Argon2id hash of a non-credential constant, generated once per
/// process. Verifying a candidate password against it costs the same as
/// verifying against a real stored hash, which keeps unknown-email logins
/// indistinguishable by latency from wrong-password logins.
pub fn dummy_password_hash() -> Result<String> {
    if let Some(hash) = DUMMY_PASSWORD_HASH.get() {
        return Ok(hash.clone());
    }
    let generated = hash_password(DUMMY_PASSWORD_VALUE)?;
    Ok(DUMMY_PASSWORD_HASH.get_or_init(|| generated).clone())
}

/// Async initialization uses the same bounded credential admission as every
/// other hash. The OnceCell only publishes a finished hash, never holds a
/// blocking initialization lock during Argon2 work. Concurrent cold callers
/// may generate redundant candidates, but only one value is published and
/// every candidate is bounded. The host prewarms before serving requests.
pub async fn dummy_password_hash_async() -> Result<String> {
    if let Some(hash) = DUMMY_PASSWORD_HASH.get() {
        return Ok(hash.clone());
    }
    let generated = hash_password_async(DUMMY_PASSWORD_VALUE.to_string()).await?;
    Ok(DUMMY_PASSWORD_HASH.get_or_init(|| generated).clone())
}

/// Perform a fixed-cost password verification on public account-lookup
/// paths so an unknown address does not return materially faster than a
/// known address. The dummy hash is prewarmed during host initialization.
pub async fn mask_auth_lookup_timing() -> Result<()> {
    let dummy_hash = dummy_password_hash_async().await?;
    verify_password_async(DUMMY_PASSWORD_VALUE.to_string(), dummy_hash).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_credential_admission_is_bounded_and_canonical() {
        assert!(is_canonical_opaque_credential(&"a".repeat(64)));
        assert!(!is_canonical_opaque_credential(&"0".repeat(64)));
        assert!(!is_canonical_opaque_credential(&"A".repeat(64)));
        assert!(!is_canonical_opaque_credential(&"a".repeat(63)));
        assert!(
            hash_presented_refresh_token(&"x".repeat(MAX_PRESENTED_REFRESH_TOKEN_BYTES)).is_some()
        );
        assert!(
            hash_presented_refresh_token(&"x".repeat(MAX_PRESENTED_REFRESH_TOKEN_BYTES + 1))
                .is_none()
        );
        assert!(hash_presented_refresh_token(" \n ").is_none());
        assert!(hash_presented_refresh_token("a\0b").is_none());
        assert!(hash_presented_refresh_token("hello world").is_none());
        assert_eq!(
            hash_presented_refresh_token(" legacy "),
            Some(hash_refresh_token("legacy"))
        );
    }

    #[tokio::test(start_paused = true)]
    async fn credential_admission_bounds_waiters_and_releases_cancelled_or_expired_waits() {
        let budget = CredentialWorkBudget::new(1, 1, Duration::from_secs(2));
        let running = budget.try_reserve().unwrap();
        assert!(matches!(
            budget.try_reserve(),
            Err(AuthError::CredentialWorkUnavailable)
        ));

        let mut queued = Box::pin(budget.reserve());
        tokio::select! {
            biased;
            _ = &mut queued => panic!("a saturated budget must wait"),
            _ = tokio::task::yield_now() => {}
        }
        assert_eq!(budget.waiting.available_permits(), 0);
        assert!(matches!(
            budget.reserve().await,
            Err(AuthError::CredentialWorkUnavailable)
        ));
        drop(queued);
        assert_eq!(budget.waiting.available_permits(), 1);

        assert!(matches!(
            budget.reserve().await,
            Err(AuthError::CredentialWorkUnavailable)
        ));
        assert_eq!(budget.waiting.available_permits(), 1);
        drop(running);
        assert!(budget.reserve().await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn credential_admission_rejects_ready_permits_at_or_after_deadline() {
        for elapsed in [
            Duration::from_millis(1_999),
            Duration::from_secs(2),
            Duration::from_millis(2_001),
        ] {
            let budget = CredentialWorkBudget::new(1, 1, Duration::from_secs(2));
            let running = budget.try_reserve().unwrap();
            let mut queued = Box::pin(budget.reserve());
            tokio::select! {
                biased;
                _ = &mut queued => panic!("a saturated budget must wait"),
                _ = tokio::task::yield_now() => {}
            }
            // Advance while the waiter is not being polled, then make both
            // the permit and the timer ready before polling it again.
            tokio::time::advance(elapsed).await;
            drop(running);
            let result = queued.await;
            if elapsed < Duration::from_secs(2) {
                assert!(result.is_ok());
            } else {
                assert!(matches!(result, Err(AuthError::CredentialWorkUnavailable)));
            }
            drop(result);
            assert_eq!(budget.waiting.available_permits(), 1);
            assert_eq!(budget.running.available_permits(), 1);
        }
    }

    #[tokio::test]
    async fn cancelled_request_keeps_running_credential_slot_until_worker_exits() {
        let budget = Arc::new(CredentialWorkBudget::new(1, 1, Duration::from_secs(2)));
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker_budget = Arc::clone(&budget);
        let request = tokio::spawn(async move {
            worker_budget
                .run(move || {
                    started_tx
                        .send(())
                        .expect("request must observe worker start");
                    release_rx.recv().expect("release blocking worker");
                    Ok(())
                })
                .await
        });
        started_rx.await.expect("blocking worker started");
        request.abort();
        assert!(request.await.unwrap_err().is_cancelled());
        assert!(matches!(
            budget.try_reserve(),
            Err(AuthError::CredentialWorkUnavailable)
        ));
        release_tx.send(()).unwrap();
        let released = budget.reserve().await.expect("worker released its slot");
        assert_eq!(budget.running.available_permits(), 0);
        drop(released);
        assert_eq!(budget.running.available_permits(), 1);
    }

    #[tokio::test]
    async fn credential_worker_failure_releases_admission() {
        let budget = CredentialWorkBudget::new(1, 1, Duration::from_secs(2));
        let failure = budget
            .run(|| -> Result<()> { panic!("fixture worker panic") })
            .await;
        assert!(matches!(failure, Err(AuthError::Internal(_))));
        assert!(budget.try_reserve().is_ok());
    }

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
    fn legacy_short_salt_or_digest_needs_rehash_even_at_current_cost() {
        // PHC fixtures use canonical base64 lengths; digest bytes are not
        // credentials. Check the classifier without expensive Argon2 work.
        for (salt_chars, digest_chars, needs_rehash) in [
            (11, 43, true),  // 8-byte salt, 32-byte digest
            (22, 22, true),  // 16-byte salt, 16-byte digest
            (22, 42, true),  // 16-byte salt, 31-byte digest
            (22, 43, false), // 16-byte salt, 32-byte digest
            (32, 64, false), // 24-byte salt, 48-byte digest
        ] {
            let hash = format!(
                "$argon2id$v=19$m={},t={},p={}${}${}",
                Params::DEFAULT_M_COST,
                Params::DEFAULT_T_COST,
                Params::DEFAULT_P_COST,
                "A".repeat(salt_chars),
                "A".repeat(digest_chars),
            );
            assert!(parse_bounded_password_hash(&hash).is_some());
            assert_eq!(password_hash_needs_rehash(&hash), needs_rehash);
        }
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
            (
                Params::DEFAULT_M_COST,
                Params::DEFAULT_T_COST,
                Params::DEFAULT_P_COST,
            ),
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
            assert!(
                PasswordHash::new(&hash).is_ok(),
                "fixture must be valid PHC"
            );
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

        for hash in [
            missing_digest,
            &unsupported_version,
            &unsupported_algorithm,
            &oversized,
        ] {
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
