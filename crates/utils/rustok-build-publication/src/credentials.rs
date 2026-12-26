use std::{
    fs::{DirBuilder, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use oci_distribution::secrets::RegistryAuth;
use rustok_modules::OciArtifactPublicationTarget;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::{Instant, timeout_at},
};
use uuid::Uuid;

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

const CREDENTIAL_REQUEST_CONTRACT: &str = "rustok.registry_credential.request";
const CREDENTIAL_RESPONSE_CONTRACT: &str = "rustok.registry_credential.response";
const PULL_CREDENTIAL_REQUEST_CONTRACT: &str = "rustok.registry_credential.pull.request";
const PULL_CREDENTIAL_RESPONSE_CONTRACT: &str = "rustok.registry_credential.pull.response";
const MAX_CREDENTIAL_BROKER_OUTPUT_BYTES: usize = 16 * 1024;
const MAX_CREDENTIAL_LEASE_SECONDS: u64 = 15 * 60;

/// Publication credentials require private Unix inputs and observation of
/// the original cooperative process group before accepting helper output.
pub(crate) fn validate_publication_process_host() -> Result<(), String> {
    if cfg!(target_os = "linux") {
        Ok(())
    } else {
        Err("build publication commands require Linux process-group observation".into())
    }
}

#[async_trait]
pub trait RegistryCredentialBroker: Send + Sync {
    async fn acquire(
        &self,
        target: &OciArtifactPublicationTarget,
        minimum_ttl: Duration,
    ) -> Result<RegistryCredentialLease, RegistryCredentialError>;

    fn is_ready(&self) -> bool;
}

pub struct CommandRegistryCredentialBroker {
    program: PathBuf,
    program_digest: String,
}

impl std::fmt::Debug for CommandRegistryCredentialBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandRegistryCredentialBroker")
            .field("program", &self.program)
            .field("program_digest", &self.program_digest)
            .finish()
    }
}

pub struct RegistryCredentialLease {
    registry: String,
    repository: String,
    username: String,
    password: String,
    expires_at_unix_seconds: u64,
    valid_until: Instant,
    expired: AtomicBool,
}

impl std::fmt::Debug for RegistryCredentialLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegistryCredentialLease")
            .field("username", &"<redacted>")
            .field("password", &"<redacted>")
            .field("expires_at_unix_seconds", &self.expires_at_unix_seconds)
            .finish()
    }
}

/// A pull-only lease cannot be supplied to publication or signing APIs that
/// require a RegistryCredentialLease. The isolated pull process is its consumer.
#[derive(Debug)]
pub struct PullRegistryCredentialLease(RegistryCredentialLease);

impl PullRegistryCredentialLease {
    pub fn registry_auth_for(
        &self,
        target: &OciArtifactPublicationTarget,
    ) -> Result<RegistryAuth, RegistryCredentialError> {
        self.0.registry_auth_for(target)
    }

    pub fn ensure_valid_for(&self, required: Duration) -> Result<(), RegistryCredentialError> {
        self.0.ensure_valid_for(required)
    }

    pub fn ensure_valid(&self) -> Result<(), RegistryCredentialError> {
        self.0.ensure_valid()
    }
}

#[derive(Debug, Error)]
pub enum RegistryCredentialError {
    #[error("registry credential request was rejected")]
    Rejected,
    #[error("registry credential request timed out")]
    TimedOut,
    #[error("registry credential broker is unavailable: {0}")]
    Unavailable(String),
}

#[derive(Serialize)]
#[serde(deny_unknown_fields)]
struct RegistryCredentialRequest<'a> {
    contract: &'static str,
    registry: &'a str,
    repository: &'a str,
    minimum_ttl_seconds: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryCredentialResponse {
    contract: String,
    registry: String,
    repository: String,
    username: String,
    password: String,
    expires_at_unix_seconds: u64,
}

impl CommandRegistryCredentialBroker {
    pub fn new(program: PathBuf, program_digest: String) -> Result<Self, String> {
        validate_publication_process_host()?;
        validate_fixed_program(&program, &program_digest, "registry credential broker")?;
        Ok(Self {
            program,
            program_digest,
        })
    }

    fn validate_runtime(&self) -> Result<(), RegistryCredentialError> {
        validate_publication_process_host().map_err(RegistryCredentialError::Unavailable)?;
        validate_fixed_program(
            &self.program,
            &self.program_digest,
            "registry credential broker",
        )
        .map_err(RegistryCredentialError::Unavailable)
    }
}

impl CommandRegistryCredentialBroker {
    /// A distinct read-only broker exchange. A publication response must
    /// never be accepted as a pull lease; the deployment helper is responsible
    /// for issuing a credential confined to repository pull.
    pub async fn acquire_pull(
        &self,
        target: &OciArtifactPublicationTarget,
        minimum_ttl: Duration,
    ) -> Result<PullRegistryCredentialLease, RegistryCredentialError> {
        self.acquire_for(
            target,
            minimum_ttl,
            PULL_CREDENTIAL_REQUEST_CONTRACT,
            PULL_CREDENTIAL_RESPONSE_CONTRACT,
        )
        .await
        .map(PullRegistryCredentialLease)
    }

    async fn acquire_for(
        &self,
        target: &OciArtifactPublicationTarget,
        minimum_ttl: Duration,
        request_contract: &'static str,
        response_contract: &'static str,
    ) -> Result<RegistryCredentialLease, RegistryCredentialError> {
        let deadline = Instant::now()
            .checked_add(minimum_ttl)
            .ok_or(RegistryCredentialError::Rejected)?;
        self.validate_runtime()?;
        target
            .validate()
            .map_err(|_| RegistryCredentialError::Rejected)?;
        let minimum_ttl_seconds = request_ttl_seconds(minimum_ttl)?;
        let request = serde_json::to_vec(&RegistryCredentialRequest {
            contract: request_contract,
            registry: &target.registry,
            repository: &target.repository,
            minimum_ttl_seconds,
        })
        .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
        let mut command = Command::new(&self.program);
        command
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let output = run_broker(&mut command, &request, deadline).await?;
        let response: RegistryCredentialResponse =
            serde_json::from_slice(&output).map_err(|_| RegistryCredentialError::Rejected)?;
        let lease = RegistryCredentialLease::from_response_for(
            response,
            target,
            minimum_ttl_seconds,
            response_contract,
        )?;
        lease.ensure_valid_for(Duration::from_secs(minimum_ttl_seconds))?;
        ensure_exchange_time(deadline)?;
        Ok(lease)
    }
}

#[async_trait]
impl RegistryCredentialBroker for CommandRegistryCredentialBroker {
    async fn acquire(
        &self,
        target: &OciArtifactPublicationTarget,
        minimum_ttl: Duration,
    ) -> Result<RegistryCredentialLease, RegistryCredentialError> {
        self.acquire_for(
            target,
            minimum_ttl,
            CREDENTIAL_REQUEST_CONTRACT,
            CREDENTIAL_RESPONSE_CONTRACT,
        )
        .await
    }

    fn is_ready(&self) -> bool {
        self.validate_runtime().is_ok()
    }
}

impl RegistryCredentialLease {
    fn from_response_for(
        response: RegistryCredentialResponse,
        target: &OciArtifactPublicationTarget,
        minimum_ttl_seconds: u64,
        response_contract: &str,
    ) -> Result<Self, RegistryCredentialError> {
        // Sample monotonic time first: clock sampling and validation consume
        // the lifetime rather than extending it.
        let observed_at = Instant::now();
        let now = current_unix_time()?;
        let remaining =
            response_lifetime(response.expires_at_unix_seconds, now, minimum_ttl_seconds)?;
        let valid_until = observed_at
            .checked_add(remaining)
            .ok_or(RegistryCredentialError::Rejected)?;
        if response.contract != response_contract
            || response.registry != target.registry
            || response.repository != target.repository
            || response.username.trim().is_empty()
            || response.username.trim() != response.username
            || response.username.chars().any(char::is_control)
            || response.username.contains(':')
            || response.password.is_empty()
            || response.password.len() > MAX_CREDENTIAL_BROKER_OUTPUT_BYTES
        {
            return Err(RegistryCredentialError::Rejected);
        }
        Ok(Self {
            registry: response.registry,
            repository: response.repository,
            username: response.username,
            password: response.password,
            expires_at_unix_seconds: response.expires_at_unix_seconds,
            valid_until,
            expired: AtomicBool::new(false),
        })
    }

    /// Expose registry authentication only after checking its exact destination.
    pub fn registry_auth_for(
        &self,
        target: &OciArtifactPublicationTarget,
    ) -> Result<RegistryAuth, RegistryCredentialError> {
        self.ensure_destination(&target.registry, &target.repository)?;
        Ok(RegistryAuth::Basic(
            self.username.clone(),
            self.password.clone(),
        ))
    }

    fn ensure_destination(
        &self,
        registry: &str,
        repository: &str,
    ) -> Result<(), RegistryCredentialError> {
        if self.registry != registry || self.repository != repository {
            return Err(RegistryCredentialError::Rejected);
        }
        self.ensure_valid()
    }

    pub fn ensure_valid(&self) -> Result<(), RegistryCredentialError> {
        self.ensure_valid_for(Duration::ZERO)
    }

    /// Verify the actual lifetime using both the original monotonic ceiling
    /// and the wire expiry. Observed expiry or clock failure is sticky.
    pub fn ensure_valid_for(&self, required: Duration) -> Result<(), RegistryCredentialError> {
        let now = current_unix_time().inspect_err(|_| {
            self.expired.store(true, Ordering::Release);
        })?;
        self.ensure_valid_for_at(required, now, Instant::now())
    }

    fn ensure_valid_for_at(
        &self,
        required: Duration,
        now_since_epoch: Duration,
        monotonic_now: Instant,
    ) -> Result<(), RegistryCredentialError> {
        if self.expired.load(Ordering::Acquire) {
            return Err(RegistryCredentialError::Rejected);
        }
        let wall = Duration::from_secs(self.expires_at_unix_seconds)
            .checked_sub(now_since_epoch)
            .filter(|remaining| {
                !remaining.is_zero()
                    && *remaining <= Duration::from_secs(MAX_CREDENTIAL_LEASE_SECONDS)
            });
        let monotonic = self
            .valid_until
            .checked_duration_since(monotonic_now)
            .filter(|remaining| !remaining.is_zero());
        let (Some(wall), Some(monotonic)) = (wall, monotonic) else {
            self.expired.store(true, Ordering::Release);
            return Err(RegistryCredentialError::Rejected);
        };
        if wall.min(monotonic) < required || self.expired.load(Ordering::Acquire) {
            return Err(RegistryCredentialError::Rejected);
        }
        Ok(())
    }

    pub(crate) fn write_cosign_docker_config(
        &self,
        registry: &str,
        repository: &str,
    ) -> Result<CosignWorkDirectory, RegistryCredentialError> {
        self.ensure_destination(registry, repository)?;
        let directory = CosignWorkDirectory::create()
            .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
        let auth = STANDARD.encode(format!("{}:{}", self.username, self.password));
        let mut auths = serde_json::Map::new();
        auths.insert(registry.to_string(), serde_json::json!({ "auth": auth }));
        let bytes = serde_json::to_vec(&serde_json::json!({ "auths": auths }))
            .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
        directory
            .write_file("config.json", &bytes)
            .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
        Ok(directory)
    }
}

/// Owns a freshly created directory. Keep it live while Cosign is running so
/// partial setup, normal completion and a dropped signing future all clean up.
pub(crate) struct CosignWorkDirectory(PathBuf);

impl CosignWorkDirectory {
    pub(crate) fn create() -> std::io::Result<Self> {
        let parent = std::env::temp_dir();
        if !parent.is_absolute() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Cosign temporary root must be absolute",
            ));
        }
        let path = parent.join(format!("rustok-cosign-{}", Uuid::new_v4()));
        #[cfg(unix)]
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        #[cfg(not(unix))]
        let builder = DirBuilder::new();
        builder.create(&path)?;
        Ok(Self(path))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn is_usable(&self) -> bool {
        std::fs::symlink_metadata(&self.0).is_ok_and(|metadata| {
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                metadata.permissions().mode() & 0o077 == 0
            }
            #[cfg(not(unix))]
            {
                false
            }
        })
    }

    pub(crate) fn write_file(&self, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
        let path = self.0.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(path)
    }
}

impl Drop for CosignWorkDirectory {
    fn drop(&mut self) {
        // remove_dir_all does not follow symlinks; the path is create-only
        // and privately owned by this guard.
        if let Err(error) = std::fs::remove_dir_all(&self.0)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(kind = ?error.kind(), "private Cosign directory cleanup failed");
        }
    }
}

/// Verifies that a deployment-selected executable is absolute, a regular
/// non-symlink file, and exactly matches its configured SHA-256 identity.
/// Isolated worker boundaries use this before every invocation of an external
/// trusted helper.
pub fn validate_fixed_program(
    path: &Path,
    expected_digest: &str,
    label: &str,
) -> Result<(), String> {
    if !path.is_absolute() || !valid_digest(expected_digest) {
        return Err(format!("{label} path or digest is invalid"));
    }
    let metadata = std::fs::symlink_metadata(path)
        .map_err(|error| format!("{label} cannot be inspected: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(format!("{label} must be a non-symlink regular file"));
    }
    let mut file = File::open(path).map_err(|error| format!("{label} cannot be read: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("{label} cannot be read: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let actual = format!("sha256:{}", hex::encode(hasher.finalize()));
    if actual != expected_digest {
        return Err(format!("{label} digest does not match"));
    }
    Ok(())
}

fn ensure_exchange_time(deadline: Instant) -> Result<(), RegistryCredentialError> {
    if Instant::now() >= deadline {
        Err(RegistryCredentialError::TimedOut)
    } else {
        Ok(())
    }
}

async fn run_broker(
    command: &mut Command,
    request: &[u8],
    deadline: Instant,
) -> Result<Vec<u8>, RegistryCredentialError> {
    validate_publication_process_host().map_err(RegistryCredentialError::Unavailable)?;
    ensure_exchange_time(deadline)?;
    #[cfg(any(unix, windows))]
    {
        use rustok_runtime::native_process::OwnedNativeChild;
        let mut child = timeout_at(deadline, OwnedNativeChild::spawn(command))
            .await
            .map_err(|_| RegistryCredentialError::TimedOut)?
            .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
        let result = async {
            let stdin = child.take_stdin().ok_or_else(|| {
                RegistryCredentialError::Unavailable(
                    "credential broker stdin is unavailable".into(),
                )
            })?;
            let stdout = child.take_stdout().ok_or_else(|| {
                RegistryCredentialError::Unavailable(
                    "credential broker stdout is unavailable".into(),
                )
            })?;
            // Do not reap the leader before stdout EOF. A descendant can
            // hold a pipe open after leader exit; retain the exact stop owner.
            let output = collect_broker_response(
                stdin,
                stdout,
                async {
                    child
                        .observe_exit()
                        .await
                        .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))
                },
                request,
                deadline,
            )
            .await?;
            let status = timeout_at(deadline, child.wait())
                .await
                .map_err(|_| RegistryCredentialError::TimedOut)?
                .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
            ensure_exchange_time(deadline)?;
            if status.code().is_none() {
                return Err(RegistryCredentialError::Unavailable(
                    "credential broker terminated by signal".into(),
                ));
            }
            if !status.success() {
                return Err(RegistryCredentialError::Rejected);
            }
            Ok(output)
        }
        .await;
        if result.is_err() {
            child.terminate().await.map_err(|error| {
                RegistryCredentialError::Unavailable(format!(
                    "credential broker settlement unconfirmed: {error}"
                ))
            })?;
        }
        result
    }
    #[cfg(not(any(unix, windows)))]
    {
        drop((command, request));
        Err(RegistryCredentialError::Unavailable(
            "unsupported publication process host".into(),
        ))
    }
}

/// Bound both pipes and child completion together. Keeping all three futures
/// in this scope closes the pipes on failure, timeout or caller cancellation.
async fn collect_broker_response(
    mut stdin: impl AsyncWrite + Unpin,
    stdout: impl AsyncRead + Unpin,
    wait: impl Future<Output = Result<(), RegistryCredentialError>>,
    request: &[u8],
    deadline: Instant,
) -> Result<Vec<u8>, RegistryCredentialError> {
    ensure_exchange_time(deadline)?;
    let write = async move {
        stdin
            .write_all(request)
            .await
            .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
        stdin
            .shutdown()
            .await
            .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))
    };
    let ((), output, ()) = timeout_at(deadline, async {
        tokio::try_join!(write, read_bounded(stdout), wait)
    })
    .await
    .map_err(|_| RegistryCredentialError::TimedOut)??;
    ensure_exchange_time(deadline)?;
    Ok(output)
}

async fn read_bounded<R>(mut reader: R) -> Result<Vec<u8>, RegistryCredentialError>
where
    R: AsyncRead + Unpin,
{
    let mut output = Vec::new();
    let mut buffer = [0_u8; 4 * 1024];
    loop {
        let read = reader
            .read(&mut buffer)
            .await
            .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
        if read == 0 {
            return Ok(output);
        }
        if output.len().saturating_add(read) > MAX_CREDENTIAL_BROKER_OUTPUT_BYTES {
            return Err(RegistryCredentialError::Rejected);
        }
        output.extend_from_slice(&buffer[..read]);
    }
}

fn valid_digest(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn response_lifetime(
    expiry: u64,
    now: Duration,
    minimum_seconds: u64,
) -> Result<Duration, RegistryCredentialError> {
    Duration::from_secs(expiry)
        .checked_sub(now)
        .filter(|duration| {
            !duration.is_zero()
                && *duration >= Duration::from_secs(minimum_seconds)
                && *duration <= Duration::from_secs(MAX_CREDENTIAL_LEASE_SECONDS)
        })
        .ok_or(RegistryCredentialError::Rejected)
}

fn request_ttl_seconds(minimum: Duration) -> Result<u64, RegistryCredentialError> {
    minimum
        .as_secs()
        .checked_add(u64::from(minimum.subsec_nanos() > 0))
        .filter(|seconds| *seconds <= MAX_CREDENTIAL_LEASE_SECONDS)
        .map(|seconds| seconds.max(1))
        .ok_or(RegistryCredentialError::Rejected)
}

fn current_unix_time() -> Result<Duration, RegistryCredentialError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))
}

#[cfg(test)]
pub(crate) fn fixture_lease(valid_for: Duration) -> RegistryCredentialLease {
    RegistryCredentialLease {
        registry: "registry.example".into(),
        repository: "rustok/modules".into(),
        username: "test-user".into(),
        password: "not-a-real-secret".into(),
        expires_at_unix_seconds: current_unix_time().unwrap().as_secs() + 600,
        valid_until: Instant::now() + valid_for,
        expired: AtomicBool::new(false),
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::atomic::AtomicBool, time::Duration};
    use tokio::time::Instant;

    use super::{
        RegistryCredentialError, RegistryCredentialLease, collect_broker_response,
        current_unix_time, request_ttl_seconds,
    };

    #[test]
    fn lease_exports_auth_only_for_the_brokers_exact_destination() {
        let target = rustok_modules::OciArtifactPublicationTarget {
            registry: "registry.example".into(),
            repository: "rustok/modules".into(),
        };
        let lease = RegistryCredentialLease::from_response_for(
            super::RegistryCredentialResponse {
                contract: super::CREDENTIAL_RESPONSE_CONTRACT.into(),
                registry: target.registry.clone(),
                repository: target.repository.clone(),
                username: "test-user".into(),
                password: "not-a-real-secret".into(),
                expires_at_unix_seconds: current_unix_time().expect("clock").as_secs() + 60,
            },
            &target,
            1,
            super::CREDENTIAL_RESPONSE_CONTRACT,
        )
        .expect("lease for the configured destination");

        assert!(lease.registry_auth_for(&target).is_ok());
        for other in [
            rustok_modules::OciArtifactPublicationTarget {
                registry: "alternate.example".into(),
                repository: target.repository.clone(),
            },
            rustok_modules::OciArtifactPublicationTarget {
                registry: target.registry.clone(),
                repository: "rustok/another-module".into(),
            },
        ] {
            assert!(matches!(
                lease.registry_auth_for(&other),
                Err(RegistryCredentialError::Rejected)
            ));
            assert!(matches!(
                lease.write_cosign_docker_config(&other.registry, &other.repository),
                Err(RegistryCredentialError::Rejected)
            ));
        }
    }

    #[test]
    fn lease_requests_round_up_and_never_clamp_to_an_insufficient_ttl() {
        assert_eq!(request_ttl_seconds(Duration::from_millis(1501)).unwrap(), 2);
        assert_eq!(request_ttl_seconds(Duration::from_secs(900)).unwrap(), 900);
        for minimum in [Duration::from_millis(900_001), Duration::MAX] {
            assert!(matches!(
                request_ttl_seconds(minimum),
                Err(RegistryCredentialError::Rejected)
            ));
        }
    }

    #[test]
    fn live_lease_must_cover_the_full_remaining_publication_time() {
        let monotonic = Instant::now();
        let lease = RegistryCredentialLease {
            registry: "registry.example".into(),
            repository: "rustok/modules".into(),
            username: "test-user".into(),
            password: "not-a-real-secret".into(),
            expires_at_unix_seconds: 100,
            valid_until: monotonic + Duration::from_millis(1250),
            expired: AtomicBool::new(false),
        };
        let now = Duration::from_millis(98_750);
        assert!(
            lease
                .ensure_valid_for_at(Duration::ZERO, now, monotonic)
                .is_ok()
        );
        assert!(
            lease
                .ensure_valid_for_at(Duration::from_millis(1250), now, monotonic)
                .is_ok()
        );
        assert!(matches!(
            lease.ensure_valid_for_at(Duration::from_millis(1251), now, monotonic),
            Err(RegistryCredentialError::Rejected)
        ));
        assert!(matches!(
            lease.ensure_valid_for_at(Duration::ZERO, Duration::from_secs(100), monotonic),
            Err(RegistryCredentialError::Rejected)
        ));
    }

    #[test]
    fn response_ttl_uses_fractional_clock_and_original_monotonic_ceiling() {
        use super::response_lifetime;
        let now = Duration::from_millis(98_750);
        assert!(response_lifetime(100, now, 2).is_err());
        assert_eq!(
            response_lifetime(101, now, 2).unwrap(),
            Duration::from_millis(2250)
        );
        let lease = super::fixture_lease(Duration::from_secs(1));
        let wall = Duration::from_secs(lease.expires_at_unix_seconds - 60);
        let expired_at = lease.valid_until;
        // A backwards wall-clock step cannot extend the time sampled when
        // the broker result was accepted.
        assert!(
            lease
                .ensure_valid_for_at(Duration::ZERO, wall, expired_at)
                .is_err()
        );
        // Nor can observing an earlier wall or monotonic sample revive it.
        assert!(
            lease
                .ensure_valid_for_at(
                    Duration::ZERO,
                    wall,
                    expired_at - Duration::from_millis(500)
                )
                .is_err()
        );
    }

    #[cfg(target_os = "linux")]
    fn shell(script: &str, directory: &super::CosignWorkDirectory) -> std::process::Command {
        use std::process::{Command, Stdio};
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", script])
            .current_dir(directory.path())
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn owned_broker_rejects_residual_members_and_oversized_output() {
        use super::{CosignWorkDirectory, run_broker};
        let directory = CosignWorkDirectory::create().unwrap();
        let mut command = shell("cat >/dev/null; printf reply", &directory);
        assert_eq!(
            run_broker(
                &mut command,
                b"request",
                Instant::now() + Duration::from_secs(3)
            )
            .await
            .unwrap(),
            b"reply"
        );
        let mut command = shell(
            "cat >/dev/null; (sleep 2; touch late) & printf reply; exit 0",
            &directory,
        );
        assert!(matches!(
            run_broker(
                &mut command,
                b"request",
                Instant::now() + Duration::from_secs(5)
            )
            .await,
            Err(RegistryCredentialError::Unavailable(_))
        ));
        let mut command = shell("cat >/dev/null; head -c 16385 /dev/zero", &directory);
        assert!(matches!(
            run_broker(
                &mut command,
                b"request",
                Instant::now() + Duration::from_secs(5)
            )
            .await,
            Err(RegistryCredentialError::Rejected)
        ));
        tokio::time::sleep(Duration::from_millis(2200)).await;
        assert!(!directory.path().join("late").exists());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn broker_timeout_and_cancellation_stop_the_original_group() {
        use super::{CosignWorkDirectory, run_broker};
        let directory = CosignWorkDirectory::create().unwrap();
        let mut command = shell("cat >/dev/null; sleep 2; touch timed-out-late", &directory);
        assert!(matches!(
            run_broker(
                &mut command,
                b"request",
                Instant::now() + Duration::from_millis(500)
            )
            .await,
            Err(RegistryCredentialError::TimedOut)
        ));
        let mut command = shell(
            "cat >/dev/null; touch started; sleep 2; touch cancelled-late",
            &directory,
        );
        let mut future = Box::pin(run_broker(
            &mut command,
            b"request",
            Instant::now() + Duration::from_secs(5),
        ));
        tokio::select! {
            result = &mut future => panic!("broker did not stay running: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(3), async {
                while !directory.path().join("started").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }) => result.unwrap(),
        }
        drop(future);
        tokio::time::sleep(Duration::from_millis(2200)).await;
        assert!(!directory.path().join("timed-out-late").exists());
        assert!(!directory.path().join("cancelled-late").exists());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn pinned_broker_acquires_only_exact_scope_after_clean_exchange() {
        use super::{
            CommandRegistryCredentialBroker, CosignWorkDirectory, RegistryCredentialBroker,
        };
        use sha2::{Digest, Sha256};
        use std::os::unix::fs::PermissionsExt;
        let directory = CosignWorkDirectory::create().unwrap();
        let expires = current_unix_time().unwrap().as_secs() + 60;
        let script = format!(
            "#!/bin/sh\ncat >/dev/null\nprintf '%s' '{}'\n",
            serde_json::json!({
                "contract": super::CREDENTIAL_RESPONSE_CONTRACT,
                "registry": "registry.example",
                "repository": "rustok/modules",
                "username": "test-user",
                "password": "test-only-not-a-secret",
                "expires_at_unix_seconds": expires
            })
        );
        let program = directory.write_file("broker", script.as_bytes()).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let broker = CommandRegistryCredentialBroker::new(
            program,
            format!("sha256:{}", hex::encode(Sha256::digest(script.as_bytes()))),
        )
        .unwrap();
        let target = rustok_modules::OciArtifactPublicationTarget {
            registry: "registry.example".into(),
            repository: "rustok/modules".into(),
        };
        let lease = broker
            .acquire(&target, Duration::from_secs(3))
            .await
            .unwrap();
        assert!(lease.registry_auth_for(&target).is_ok());
        let debug = format!("{lease:?}");
        assert!(!debug.contains("test-user"));
        assert!(!debug.contains("test-only-not-a-secret"));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn dedicated_pull_exchange_rejects_publication_contract_and_wrong_destination() {
        use super::{
            CommandRegistryCredentialBroker, CosignWorkDirectory, RegistryCredentialBroker,
        };
        use sha2::{Digest, Sha256};
        use std::os::unix::fs::PermissionsExt;
        let directory = CosignWorkDirectory::create().unwrap();
        let expires = current_unix_time().unwrap().as_secs() + 60;
        let target = rustok_modules::OciArtifactPublicationTarget {
            registry: "registry.example".into(),
            repository: "rustok/modules".into(),
        };
        for (index, contract, repository, accepted) in [
            (
                0,
                super::PULL_CREDENTIAL_RESPONSE_CONTRACT,
                "rustok/modules",
                true,
            ),
            (
                1,
                super::CREDENTIAL_RESPONSE_CONTRACT,
                "rustok/modules",
                false,
            ),
            (
                2,
                super::PULL_CREDENTIAL_RESPONSE_CONTRACT,
                "rustok/different",
                false,
            ),
        ] {
            let response = serde_json::json!({
                "contract": contract, "registry": target.registry, "repository": repository,
                "username": "pull-test-user", "password": "fixture-only-password",
                "expires_at_unix_seconds": expires
            });
            let script = format!(
                "#!/bin/sh\ninput=$(cat)\ncase \"$input\" in *'rustok.registry_credential.pull.request'*) ;; *) exit 4;; esac\nprintf '%s' '{}'\n",
                response
            );
            let program = directory
                .write_file(&format!("pull-broker-{index}"), script.as_bytes())
                .unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
            let broker = CommandRegistryCredentialBroker::new(
                program,
                format!("sha256:{}", hex::encode(Sha256::digest(script.as_bytes()))),
            )
            .unwrap();
            let result = broker.acquire_pull(&target, Duration::from_secs(3)).await;
            assert_eq!(result.is_ok(), accepted);
            if let Ok(lease) = result {
                assert!(lease.registry_auth_for(&target).is_ok());
                assert!(!format!("{lease:?}").contains("fixture-only-password"));
            }
            assert!(
                broker
                    .acquire(&target, Duration::from_secs(3))
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn broker_exchange_delivers_the_complete_response() {
        let response = collect_broker_response(
            tokio::io::sink(),
            &b"reply"[..],
            std::future::ready(Ok(())),
            b"request",
            Instant::now() + Duration::from_secs(1),
        )
        .await
        .expect("completed exchange");

        assert_eq!(response, b"reply");
    }

    #[tokio::test]
    async fn broker_exchange_times_out_until_the_response_stream_finishes() {
        let (reader, writer) = tokio::io::duplex(16);
        let result = collect_broker_response(
            tokio::io::sink(),
            reader,
            std::future::ready(Ok(())),
            b"request",
            Instant::now() + Duration::from_millis(25),
        )
        .await;
        drop(writer);

        assert!(matches!(result, Err(RegistryCredentialError::TimedOut)));
    }

    #[tokio::test]
    async fn broker_exchange_times_out_under_request_backpressure() {
        let (writer, reader) = tokio::io::duplex(1);
        let result = collect_broker_response(
            writer,
            tokio::io::empty(),
            std::future::ready(Ok(())),
            b"request",
            Instant::now() + Duration::from_millis(25),
        )
        .await;
        drop(reader);

        assert!(matches!(result, Err(RegistryCredentialError::TimedOut)));
    }

    #[tokio::test]
    async fn cancelling_cosign_staging_removes_both_private_inputs() {
        let (staged, observe) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let lease = RegistryCredentialLease {
                registry: "registry.example".into(),
                repository: "rustok/modules".into(),
                username: "test-user".into(),
                password: "not-a-real-secret".into(),
                expires_at_unix_seconds: current_unix_time().expect("clock").as_secs() + 60,
                valid_until: Instant::now() + Duration::from_secs(59),
                expired: AtomicBool::new(false),
            };
            let dir = lease
                .write_cosign_docker_config("registry.example", "rustok/modules")
                .expect("stage Docker config");
            let predicate = br#"{"bomFormat":"CycloneDX"}"#;
            let predicate_path = dir
                .write_file("predicate.json", predicate)
                .expect("stage predicate");
            assert_eq!(
                dir.write_file("predicate.json", b"other")
                    .expect_err("must not overwrite the predicate")
                    .kind(),
                std::io::ErrorKind::AlreadyExists
            );
            assert_eq!(
                std::fs::read(&predicate_path).expect("predicate"),
                predicate
            );
            staged
                .send(dir.path().to_owned())
                .expect("publish staged directory");
            std::future::pending::<()>().await;
            drop(dir);
        });
        let dir = observe.await.expect("staged inputs");
        assert!(dir.join("config.json").is_file());
        assert!(dir.join("predicate.json").is_file());
        task.abort();
        assert!(task.await.expect_err("task was cancelled").is_cancelled());
        assert!(!dir.exists());
    }
}
