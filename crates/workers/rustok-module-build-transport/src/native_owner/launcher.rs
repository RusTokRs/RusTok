//! Concrete trusted owner process composition. Neither the worker client nor
//! a RPC may provision grants, choose trust material or open the owner DB.
use super::*;
use oci_distribution::secrets::RegistryAuth;
use rustok_build_source::CasArchiveStore;
use rustok_modules::{
    ModuleControlPlane, ModuleStaticDistributionBootstrapReceipt,
    ModuleStaticDistributionInstallBinding, NativeOwnerAssignment, NativeOwnerAuthorityRegistry,
    NativeOwnerGrants, NativeOwnerPeerBinding, NativeReleaseInstallBinding,
    NativeReleaseInstallGrant, NativeReleaseInstallRegistry, NativeReleaseInstallRequest,
    NativeReleaseInstallSelection, NativeReleaseInstallService, NativeReleasePreparedTarget,
    NativeServerPublicationError, OciNativeServerPublicationVerifier,
    OciNativeServerSignatureBundleReader,
};
use rustok_verification_worker::{
    CosignExecutionEnvironment, CosignNativeServerSignatureVerifier, NativeServerSignaturePolicy,
};
use rustok_worker_transport::{MutualTlsListenerConfig, WorkerAdmission, shutdown_signal};
use sea_orm::{Database, DatabaseConnection};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use thiserror::Error;

const MAX_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_SECRET_BYTES: u64 = 8192;

#[derive(Debug, Error)]
pub enum NativeOwnerHostError {
    #[error("native owner host configuration is invalid: {0}")]
    Configuration(&'static str),
    #[error("native owner host configuration or credential file unavailable")]
    File,
    #[error("native owner database unavailable")]
    Database,
    #[error("native owner authorization operation refused: {0}")]
    Authorization(&'static str),
    #[error("native owner trust verifier unavailable")]
    Verification,
    #[error("native owner executable cache materialization failed")]
    Materialization,
    #[error("native owner TLS listener unavailable")]
    Listener,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum RegistryCredentials {
    Anonymous,
    BasicFiles {
        username_file: PathBuf,
        password_file: PathBuf,
    },
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerHostConfig {
    contract: String,
    cas_root: PathBuf,
    signature_policy: NativeServerSignaturePolicy,
    cosign_program: PathBuf,
    cosign_digest: String,
    verification_timeout_ms: u64,
    renewal_concurrency: usize,
    registry_credentials: RegistryCredentials,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerAuthorizationConfig {
    contract: String,
    command: NativeOwnerAuthorizationCommand,
}

/// The trusted operator selects an exact installer request and an already
/// pinned owner verification configuration. Neither is accepted over worker RPC.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerInstallConfig {
    contract: String,
    host_config_path: PathBuf,
    host_config_digest: String,
    request: NativeReleaseInstallRequest,
}

/// Explicit deployment-side mutation only. An owner listener never runs
/// these commands on startup; provision and revoke with the trusted operator
/// DB connection. Worker connections cannot deserialize any of these DTOs.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeOwnerAuthorizationCommand {
    RegisterPeer {
        peer: NativeOwnerPeerBinding,
    },
    ChangePeer {
        expected: NativeOwnerPeerBinding,
        desired: NativeOwnerPeerBinding,
    },
    Assign {
        assignment: Box<NativeOwnerAssignment>,
    },
    ChangeGrants {
        build_id: Uuid,
        expected: NativeOwnerGrants,
        desired: NativeOwnerGrants,
    },
    ApproveInstall {
        grant: Box<NativeReleaseInstallGrant>,
    },
    RevokeInstall {
        expected: Box<NativeReleaseInstallGrant>,
    },
}

fn read_file(path: &Path, max: u64, private: bool) -> Result<Vec<u8>, NativeOwnerHostError> {
    if !path.is_absolute() {
        return Err(NativeOwnerHostError::Configuration(
            "absolute config or credential path required",
        ));
    }
    let metadata = fs::symlink_metadata(path).map_err(|_| NativeOwnerHostError::File)?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() == 0
        || metadata.len() > max
    {
        return Err(NativeOwnerHostError::File);
    }
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(NativeOwnerHostError::File);
        }
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| NativeOwnerHostError::File)?
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| NativeOwnerHostError::File)?;
    if bytes.is_empty() || bytes.len() as u64 > max {
        return Err(NativeOwnerHostError::File);
    }
    Ok(bytes)
}

fn read_pinned(path: &Path, digest: &str) -> Result<Vec<u8>, NativeOwnerHostError> {
    let bytes = read_file(path, MAX_CONFIG_BYTES, false)?;
    if sha2_local::digest(&bytes) != digest {
        return Err(NativeOwnerHostError::Configuration(
            "config digest mismatch",
        ));
    }
    Ok(bytes)
}

impl NativeOwnerHostConfig {
    pub fn load(path: &Path, digest: &str) -> Result<Self, NativeOwnerHostError> {
        let config: Self = serde_json::from_slice(&read_pinned(path, digest)?)
            .map_err(|_| NativeOwnerHostError::Configuration("config JSON shape"))?;
        if config.contract != "rustok.native-owner.host"
            || !config.cas_root.is_absolute()
            || !config.cosign_program.is_absolute()
            || !config.signature_policy.public_key_path.is_absolute()
            || !config.signature_policy.trusted_root_path.is_absolute()
            || config.verification_timeout_ms == 0
            || config.verification_timeout_ms > 300_000
            || !(1..=64).contains(&config.renewal_concurrency)
        {
            return Err(NativeOwnerHostError::Configuration(
                "host contract, paths or limits",
            ));
        }
        Ok(config)
    }
}
impl NativeOwnerAuthorizationConfig {
    pub fn load(path: &Path, digest: &str) -> Result<Self, NativeOwnerHostError> {
        let config: Self = serde_json::from_slice(&read_pinned(path, digest)?)
            .map_err(|_| NativeOwnerHostError::Configuration("config JSON shape"))?;
        if config.contract != "rustok.native-owner.authorization" {
            return Err(NativeOwnerHostError::Configuration(
                "authorization contract",
            ));
        }
        Ok(config)
    }
}

async fn connect_owner_db() -> Result<DatabaseConnection, NativeOwnerHostError> {
    let url = std::env::var("RUSTOK_NATIVE_OWNER_DATABASE_URL")
        .map_err(|_| NativeOwnerHostError::Database)?;
    if !(url.starts_with("postgres://")
        || url.starts_with("postgresql://")
        || url.starts_with("sqlite:"))
    {
        return Err(NativeOwnerHostError::Database);
    }
    Database::connect(url)
        .await
        .map_err(|_| NativeOwnerHostError::Database)
}

impl NativeOwnerInstallConfig {
    pub fn load(path: &Path, digest: &str) -> Result<Self, NativeOwnerHostError> {
        let config: Self = serde_json::from_slice(&read_pinned(path, digest)?)
            .map_err(|_| NativeOwnerHostError::Configuration("install config JSON shape"))?;
        if config.contract != "rustok.native-owner.installation"
            || !config.host_config_path.is_absolute()
            || config.request.validate().is_err()
        {
            return Err(NativeOwnerHostError::Configuration(
                "install contract or exact request",
            ));
        }
        Ok(config)
    }
}

fn install_error(error: NativeServerPublicationError) -> NativeOwnerHostError {
    match error {
        NativeServerPublicationError::Store(_) | NativeServerPublicationError::Lease(_) => {
            NativeOwnerHostError::Database
        }
        NativeServerPublicationError::Materialization => NativeOwnerHostError::Materialization,
        NativeServerPublicationError::VerificationRejected
        | NativeServerPublicationError::VerificationUnavailable => {
            NativeOwnerHostError::Verification
        }
        _ => NativeOwnerHostError::Authorization(
            "native installation grant or admitted source is unavailable or changed",
        ),
    }
}

fn registry_error(error: rustok_modules::NativeOwnerRegistryError) -> NativeOwnerHostError {
    use rustok_modules::NativeOwnerRegistryError as E;
    match error {
        E::Store(_) | E::Clock(_) => NativeOwnerHostError::Database,
        E::Conflict => NativeOwnerHostError::Authorization("current identity or grant conflict"),
        E::Denied => NativeOwnerHostError::Authorization("not currently authorized"),
        _ => NativeOwnerHostError::Authorization("invalid reviewed assignment"),
    }
}

/// Separate trusted provision operation; no migrations or permission writes
/// occur in serve_native_owner_host. Successful assign replay never reenables
/// a withdrawn grant, and changes require the expected current data.
pub async fn run_native_owner_authorization(
    config: NativeOwnerAuthorizationConfig,
) -> Result<(), NativeOwnerHostError> {
    let db = connect_owner_db().await?;
    let registry = NativeOwnerAuthorityRegistry::new(db.clone());
    registry.validate_ready().await.map_err(registry_error)?;
    match config.command {
        NativeOwnerAuthorizationCommand::RegisterPeer { peer } => {
            registry.register_peer(peer).await.map_err(registry_error)?;
        }
        NativeOwnerAuthorizationCommand::ChangePeer { expected, desired } => {
            registry
                .change_peer(expected, desired)
                .await
                .map_err(registry_error)?;
        }
        NativeOwnerAuthorizationCommand::Assign { assignment } => {
            registry.assign(*assignment).await.map_err(registry_error)?;
        }
        NativeOwnerAuthorizationCommand::ChangeGrants {
            build_id,
            expected,
            desired,
        } => {
            registry
                .change_grants(build_id, expected, desired)
                .await
                .map_err(registry_error)?;
        }
        NativeOwnerAuthorizationCommand::ApproveInstall { grant } => {
            NativeReleaseInstallRegistry::new(db)
                .approve(*grant)
                .await
                .map_err(install_error)?;
        }
        NativeOwnerAuthorizationCommand::RevokeInstall { expected } => {
            NativeReleaseInstallRegistry::new(db)
                .revoke(*expected)
                .await
                .map_err(install_error)?;
        }
    }
    Ok(())
}

fn read_secret(path: &Path) -> Result<String, NativeOwnerHostError> {
    let bytes = read_file(path, MAX_SECRET_BYTES, true)?;
    let value = String::from_utf8(bytes).map_err(|_| NativeOwnerHostError::File)?;
    let trimmed = value.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(NativeOwnerHostError::File);
    }
    Ok(trimmed.to_owned())
}
fn registry_auth(config: &RegistryCredentials) -> Result<RegistryAuth, NativeOwnerHostError> {
    match config {
        RegistryCredentials::Anonymous => Ok(RegistryAuth::Anonymous),
        RegistryCredentials::BasicFiles {
            username_file,
            password_file,
        } => Ok(RegistryAuth::Basic(
            read_secret(username_file)?,
            read_secret(password_file)?,
        )),
    }
}

type StrictNativeVerifier = OciNativeServerPublicationVerifier<
    CosignNativeServerSignatureVerifier<OciNativeServerSignatureBundleReader>,
>;

fn compose_native_verifier(
    config: NativeOwnerHostConfig,
) -> Result<(CasArchiveStore, Arc<StrictNativeVerifier>), NativeOwnerHostError> {
    let verification_timeout = Duration::from_millis(config.verification_timeout_ms);
    let source = CasArchiveStore::new(config.cas_root)
        .map_err(|_| NativeOwnerHostError::Configuration("owner CAS unavailable"))?;
    let auth = registry_auth(&config.registry_credentials)?;
    let reader = OciNativeServerSignatureBundleReader::strict(auth.clone())
        .map_err(|_| NativeOwnerHostError::Verification)?;
    let signer = CosignNativeServerSignatureVerifier::new(
        config.signature_policy,
        reader,
        config.cosign_program,
        config.cosign_digest,
        verification_timeout,
        CosignExecutionEnvironment::default(),
    )
    .map_err(|_| NativeOwnerHostError::Verification)?;
    let verifier = Arc::new(
        OciNativeServerPublicationVerifier::strict(auth, signer)
            .map_err(|_| NativeOwnerHostError::Verification)?,
    );
    Ok((source, verifier))
}

/// Trusted executable preflight, independent from worker mTLS and its
/// assignment. The returned binding is descriptive, not an install token.
pub async fn run_native_owner_install_preflight(
    config: NativeOwnerInstallConfig,
) -> Result<NativeReleaseInstallBinding, NativeOwnerHostError> {
    let (service, selection) = prepare_native_owner_install(config).await?;
    service
        .check_current(&selection)
        .await
        .map_err(install_error)?;
    Ok(selection.binding().clone())
}

/// Trusted operator-only cache stage. The local target must carry its existing
/// instance marker, and its identity must exactly match the approved target.
pub async fn run_native_owner_install_stage(
    config: NativeOwnerInstallConfig,
    instance_root: &Path,
) -> Result<NativeReleaseInstallBinding, NativeOwnerHostError> {
    let (service, selection) = prepare_native_owner_install(config).await?;
    service
        .stage_executables(&selection, instance_root)
        .await
        .map_err(install_error)?;
    Ok(selection.binding().clone())
}

/// Prepare already staged, exactly admitted roles; returns only the existing
/// local materialization receipts, never a rollout or execution credential.
pub async fn run_native_owner_install_materialize(
    config: NativeOwnerInstallConfig,
    instance_root: &Path,
) -> Result<Vec<rustok_runtime::RoleMaterializationReceipt>, NativeOwnerHostError> {
    let (service, selection) = prepare_native_owner_install(config).await?;
    service
        .materialize_selected_roles(&selection, instance_root)
        .await
        .map_err(install_error)
}

/// Observe the exact prepared binary under the current independent grant.
pub async fn run_native_owner_install_probe(
    config: NativeOwnerInstallConfig,
    instance_root: &Path,
) -> Result<rustok_runtime::NativeStartupProbeResponse, NativeOwnerHostError> {
    let (service, selection) = prepare_native_owner_install(config).await?;
    Box::pin(service.probe_prepared_roles(&selection, instance_root))
        .await
        .map_err(install_error)
}

/// Complete local preparation with one independently verified selection.
/// Evidence is returned only after the existing stages and offline probe.
pub async fn run_native_owner_install_prepare_local(
    config: NativeOwnerInstallConfig,
    instance_root: &Path,
) -> Result<NativeReleasePreparedTarget, NativeOwnerHostError> {
    let (service, selection) = prepare_native_owner_install(config).await?;
    Box::pin(service.prepare_local_target(&selection, instance_root))
        .await
        .map_err(install_error)
}

/// Compare the already independently signed bootstrap receipt used by the
/// existing installer with the owner admission and an actual local probe.
/// The supervisor trust anchor is deployment-provisioned, never worker input.
pub async fn run_native_owner_install_verify_bootstrap(
    config: NativeOwnerInstallConfig,
    instance_root: &Path,
) -> Result<String, NativeOwnerHostError> {
    let (service, selection) = prepare_native_owner_install(config).await?;
    let (receipt, key) = bootstrap_inputs()?;
    Box::pin(service.verify_bootstrap_handoff(&selection, instance_root, &receipt, &key))
        .await
        .map_err(install_error)
}

/// The actual installer imports the signed first-install receipt. This
/// explicit host-only action only resolves and checks that current ledger
/// on the separately provisioned target database.
pub async fn run_native_owner_install_verify_imported_bootstrap(
    config: NativeOwnerInstallConfig,
    instance_root: &Path,
) -> Result<ModuleStaticDistributionInstallBinding, NativeOwnerHostError> {
    let (service, selection) = prepare_native_owner_install(config).await?;
    let (receipt, key) = bootstrap_inputs()?;
    let url = std::env::var("RUSTOK_NATIVE_INSTALL_TARGET_DATABASE_URL")
        .map_err(|_| NativeOwnerHostError::Database)?;
    if !(url.starts_with("postgres://")
        || url.starts_with("postgresql://")
        || url.starts_with("sqlite:"))
    {
        return Err(NativeOwnerHostError::Database);
    }
    let target_db = tokio::time::timeout(Duration::from_secs(5), Database::connect(url))
        .await
        .map_err(|_| NativeOwnerHostError::Database)?
        .map_err(|_| NativeOwnerHostError::Database)?;
    Box::pin(service.verify_imported_bootstrap_handoff(
        &selection,
        instance_root,
        &receipt,
        &key,
        &target_db,
    ))
    .await
    .map_err(install_error)
}

fn bootstrap_inputs()
-> Result<(ModuleStaticDistributionBootstrapReceipt, String), NativeOwnerHostError> {
    let path = PathBuf::from(
        std::env::var_os("RUSTOK_INSTALL_BASE_DISTRIBUTION_RECEIPT").ok_or(
            NativeOwnerHostError::Configuration("bootstrap receipt path required"),
        )?,
    );
    let key = std::env::var("RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY")
        .map_err(|_| NativeOwnerHostError::Configuration("bootstrap public key required"))?;
    let bytes = read_file(&path, 256 * 1024, false)?;
    let receipt: ModuleStaticDistributionBootstrapReceipt = serde_json::from_slice(&bytes)
        .map_err(|_| NativeOwnerHostError::Configuration("bootstrap receipt JSON shape"))?;
    Ok((receipt, key))
}

async fn prepare_native_owner_install(
    config: NativeOwnerInstallConfig,
) -> Result<
    (
        NativeReleaseInstallService<Arc<StrictNativeVerifier>>,
        NativeReleaseInstallSelection,
    ),
    NativeOwnerHostError,
> {
    let host = NativeOwnerHostConfig::load(&config.host_config_path, &config.host_config_digest)?;
    let db = connect_owner_db().await?;
    NativeOwnerAuthorityRegistry::new(db.clone())
        .validate_ready()
        .await
        .map_err(registry_error)?;
    let (source, verifier) = compose_native_verifier(host)?;
    let service = ModuleControlPlane::new(db).native_release_installation(verifier, source);
    let selection = service
        .prepare(config.request)
        .await
        .map_err(install_error)?;
    Ok((service, selection))
}

/// Connect the actual strict OCI verifier and pinned public-key Cosign
/// verifier. Public-key verification has no signing/KMS provider environment.
/// Bind only authenticated TLS with independent, bounded renewal admission.
pub async fn serve_native_owner_host(
    config: NativeOwnerHostConfig,
) -> Result<(), NativeOwnerHostError> {
    let listener = MutualTlsListenerConfig::from_env_prefix(
        "RUSTOK_NATIVE_OWNER",
        NATIVE_OWNER_MAX_MESSAGE_BYTES,
    )
    .map_err(|_| NativeOwnerHostError::Listener)?;
    let verification_timeout = Duration::from_millis(config.verification_timeout_ms);
    let total = listener
        .concurrency_limit
        .checked_add(config.renewal_concurrency)
        .filter(|total| *total <= 256)
        .ok_or(NativeOwnerHostError::Configuration("listener concurrency"))?;
    if listener.request_timeout < verification_timeout {
        return Err(NativeOwnerHostError::Configuration(
            "listener timeout below verifier timeout",
        ));
    }
    let db = connect_owner_db().await?;
    let registry = NativeOwnerAuthorityRegistry::new(db.clone());
    registry.validate_ready().await.map_err(registry_error)?;
    let renewal_concurrency = config.renewal_concurrency;
    let (source, verifier) = compose_native_verifier(config)?;
    let host = Arc::new(NativeBuildOwnerHost::new(
        ModuleControlPlane::new(db),
        RegistryNativeOwnerResolver::new(registry),
        verifier,
        source,
    ));
    let operations =
        WorkerAdmission::from_listener(&listener).map_err(|_| NativeOwnerHostError::Listener)?;
    let renewals = WorkerAdmission::new(renewal_concurrency, listener.admission_timeout)
        .map_err(|_| NativeOwnerHostError::Listener)?;
    listener
        .server()
        .map_err(|_| NativeOwnerHostError::Listener)?
        .concurrency_limit_per_connection(total)
        .timeout(listener.request_timeout)
        .add_service(
            NativeBuildOwnerGrpcService::new(host, operations, renewals)
                .into_tonic_service()
                .max_decoding_message_size(listener.max_message_size)
                .max_encoding_message_size(listener.max_message_size),
        )
        .serve_with_shutdown(listener.address, shutdown_signal())
        .await
        .map_err(|_| NativeOwnerHostError::Listener)
}
