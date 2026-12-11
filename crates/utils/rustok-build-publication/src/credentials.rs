use std::{
    fs::{DirBuilder, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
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
    process::Command,
    time::timeout,
};
use uuid::Uuid;

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

const CREDENTIAL_REQUEST_CONTRACT: &str = "rustok.registry_credential.request";
const CREDENTIAL_RESPONSE_CONTRACT: &str = "rustok.registry_credential.response";
const MAX_CREDENTIAL_BROKER_OUTPUT_BYTES: usize = 16 * 1024;
const MAX_CREDENTIAL_LEASE_SECONDS: u64 = 15 * 60;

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
}

impl std::fmt::Debug for RegistryCredentialLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegistryCredentialLease")
            .field("username", &self.username)
            .field("password", &"<redacted>")
            .field("expires_at_unix_seconds", &self.expires_at_unix_seconds)
            .finish()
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
        validate_fixed_program(&program, &program_digest, "registry credential broker")?;
        Ok(Self {
            program,
            program_digest,
        })
    }

    fn validate_runtime(&self) -> Result<(), RegistryCredentialError> {
        validate_fixed_program(
            &self.program,
            &self.program_digest,
            "registry credential broker",
        )
        .map_err(RegistryCredentialError::Unavailable)
    }
}

#[async_trait]
impl RegistryCredentialBroker for CommandRegistryCredentialBroker {
    async fn acquire(
        &self,
        target: &OciArtifactPublicationTarget,
        minimum_ttl: Duration,
    ) -> Result<RegistryCredentialLease, RegistryCredentialError> {
        self.validate_runtime()?;
        target
            .validate()
            .map_err(|_| RegistryCredentialError::Rejected)?;
        let minimum_ttl_seconds = request_ttl_seconds(minimum_ttl)?;
        let request = serde_json::to_vec(&RegistryCredentialRequest {
            contract: CREDENTIAL_REQUEST_CONTRACT,
            registry: &target.registry,
            repository: &target.repository,
            minimum_ttl_seconds,
        })
        .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
        let mut child = Command::new(&self.program)
            .env_clear()
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
        let stdin = child.stdin.take().ok_or_else(|| {
            RegistryCredentialError::Unavailable(
                "credential broker stdin is unavailable".to_string(),
            )
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            RegistryCredentialError::Unavailable(
                "credential broker stdout is unavailable".to_string(),
            )
        })?;
        let wait = async {
            let status = child
                .wait()
                .await
                .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))?;
            if !status.success() {
                return Err(RegistryCredentialError::Rejected);
            }
            Ok(())
        };
        let output = collect_broker_response(stdin, stdout, wait, &request, minimum_ttl).await?;
        let response: RegistryCredentialResponse =
            serde_json::from_slice(&output).map_err(|_| RegistryCredentialError::Rejected)?;
        RegistryCredentialLease::from_response(response, target, minimum_ttl_seconds)
    }

    fn is_ready(&self) -> bool {
        self.validate_runtime().is_ok()
    }
}

impl RegistryCredentialLease {
    fn from_response(
        response: RegistryCredentialResponse,
        target: &OciArtifactPublicationTarget,
        minimum_ttl_seconds: u64,
    ) -> Result<Self, RegistryCredentialError> {
        let now = current_unix_time()?.as_secs();
        if response.contract != CREDENTIAL_RESPONSE_CONTRACT
            || response.registry != target.registry
            || response.repository != target.repository
            || response.username.trim().is_empty()
            || response.username.trim() != response.username
            || response.username.chars().any(char::is_control)
            || response.password.is_empty()
            || response.password.len() > MAX_CREDENTIAL_BROKER_OUTPUT_BYTES
            || response.expires_at_unix_seconds < now.saturating_add(minimum_ttl_seconds)
            || response.expires_at_unix_seconds > now.saturating_add(MAX_CREDENTIAL_LEASE_SECONDS)
        {
            return Err(RegistryCredentialError::Rejected);
        }
        Ok(Self {
            registry: response.registry,
            repository: response.repository,
            username: response.username,
            password: response.password,
            expires_at_unix_seconds: response.expires_at_unix_seconds,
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

    /// Verify the actual lifetime, without rounding the current time down to
    /// the registry broker's whole-second wire representation.
    pub(crate) fn ensure_valid_for(
        &self,
        required: Duration,
    ) -> Result<(), RegistryCredentialError> {
        self.ensure_valid_for_at(required, current_unix_time()?)
    }

    fn ensure_valid_for_at(
        &self,
        required: Duration,
        now_since_epoch: Duration,
    ) -> Result<(), RegistryCredentialError> {
        let remaining = Duration::from_secs(self.expires_at_unix_seconds)
            .checked_sub(now_since_epoch)
            .filter(|remaining| !remaining.is_zero() && *remaining >= required)
            .ok_or(RegistryCredentialError::Rejected)?;
        if remaining > Duration::from_secs(MAX_CREDENTIAL_LEASE_SECONDS) {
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
        let _ = std::fs::remove_dir_all(&self.0);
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

/// Bound both pipes and child completion together. Keeping all three futures
/// in this scope closes the pipes on failure, timeout or caller cancellation.
async fn collect_broker_response(
    mut stdin: impl AsyncWrite + Unpin,
    stdout: impl AsyncRead + Unpin,
    wait: impl Future<Output = Result<(), RegistryCredentialError>>,
    request: &[u8],
    execution_timeout: Duration,
) -> Result<Vec<u8>, RegistryCredentialError> {
    let write = async move {
        stdin
            .write_all(request)
            .await
            .map_err(|error| RegistryCredentialError::Unavailable(error.to_string()))
    };
    let read = async move {
        read_bounded(stdout)
            .await
            .map_err(|_| RegistryCredentialError::Rejected)
    };
    let ((), output, ()) = timeout(execution_timeout, async {
        tokio::try_join!(write, read, wait)
    })
    .await
    .map_err(|_| RegistryCredentialError::TimedOut)??;
    Ok(output)
}

async fn read_bounded<R>(mut reader: R) -> Result<Vec<u8>, ()>
where
    R: AsyncRead + Unpin,
{
    let mut output = Vec::new();
    let mut buffer = [0_u8; 4 * 1024];
    loop {
        let read = reader.read(&mut buffer).await.map_err(|_| ())?;
        if read == 0 {
            return Ok(output);
        }
        if output.len().saturating_add(read) > MAX_CREDENTIAL_BROKER_OUTPUT_BYTES {
            return Err(());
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
mod tests {
    use std::time::Duration;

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
        let lease = RegistryCredentialLease::from_response(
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
        let lease = RegistryCredentialLease {
            registry: "registry.example".into(),
            repository: "rustok/modules".into(),
            username: "test-user".into(),
            password: "not-a-real-secret".into(),
            expires_at_unix_seconds: 100,
        };
        let now = Duration::from_millis(98_750);
        assert!(lease.ensure_valid_for_at(Duration::ZERO, now).is_ok());
        assert!(
            lease
                .ensure_valid_for_at(Duration::from_millis(1250), now)
                .is_ok()
        );
        assert!(matches!(
            lease.ensure_valid_for_at(Duration::from_millis(1251), now),
            Err(RegistryCredentialError::Rejected)
        ));
        assert!(matches!(
            lease.ensure_valid_for_at(Duration::ZERO, Duration::from_secs(100)),
            Err(RegistryCredentialError::Rejected)
        ));
    }

    #[tokio::test]
    async fn broker_exchange_delivers_the_complete_response() {
        let response = collect_broker_response(
            tokio::io::sink(),
            &b"reply"[..],
            std::future::ready(Ok(())),
            b"request",
            Duration::from_secs(1),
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
            Duration::from_millis(25),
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
            Duration::from_millis(25),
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
