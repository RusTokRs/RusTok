//! Worker-side orchestration. The launcher receives a deployment-pinned
//! assignment; it never opens the owner's database or synthesizes an actor.
use super::*;
use crate::publisher::publish_remote_native_bundle;
use release::{drive_bundle_publication, journal::ReleaseJournal};
use rustok_module_build_transport::native_owner::{
    NativeOwnerAdmissionReceipt, NativeOwnerAdmitRequest, NativeOwnerBundleTicket,
    NativeOwnerReleaseRequest,
};
use rustok_worker_transport::MutualTlsClientConfig;
use std::path::PathBuf;
use tonic::transport::Endpoint;

const MAX_LAUNCHER_CONFIG_BYTES: u64 = 64 * 1024;
const MAX_RPC_TIMEOUT_SECONDS: u64 = 600;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeRemoteReleaseHandoffRequest {
    pub server: NativeServerHandoffRequest,
    pub release_request_id: Uuid,
    /// Deployment-selected identity, checked locally against the actual
    /// authenticated owner claim. Never submitted as worker authority.
    pub expected_worker_id: Uuid,
}

impl NativeRemoteReleaseHandoffRequest {
    fn validate(&self) -> Result<(), NativeServerHandoffError> {
        validate_request(&self.server)?;
        if self.release_request_id.is_nil() || self.expected_worker_id.is_nil() {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PinnedConfig {
    path: PathBuf,
    digest: String,
}

/// One current native launcher config, supplied by the deployment, not a
/// candidate. Tool/publisher paths come from separately hashed local configs.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeRemoteLauncherConfig {
    contract: String,
    endpoint: String,
    rpc_timeout_seconds: u64,
    attempt_dir: PathBuf,
    job_config: PinnedConfig,
    admin_toolchain: Option<PinnedConfig>,
    request: NativeRemoteReleaseHandoffRequest,
}

impl NativeRemoteLauncherConfig {
    pub fn load(path: &Path, expected_digest: &str) -> Result<Self, NativeServerHandoffError> {
        if !path.is_absolute() {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        let bytes = crate::job::read_bounded_regular(path, MAX_LAUNCHER_CONFIG_BYTES)?;
        if crate::job::digest_bytes(&bytes) != expected_digest {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        let config: Self =
            serde_json::from_slice(&bytes).map_err(|_| NativeServerHandoffError::InvalidAttempt)?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<Endpoint, NativeServerHandoffError> {
        self.request.validate()?;
        let endpoint = Endpoint::from_shared(self.endpoint.clone())
            .map_err(|_| NativeServerHandoffError::InvalidAttempt)?;
        if self.contract != "rustok.native-worker.launch"
            || endpoint.uri().scheme_str() != Some("https")
            || self.rpc_timeout_seconds == 0
            || self.rpc_timeout_seconds > MAX_RPC_TIMEOUT_SECONDS
            || !self.attempt_dir.is_absolute()
            || !self.job_config.path.is_absolute()
            || !crate::job::valid_digest(&self.job_config.digest)
            || self.admin_toolchain.as_ref().is_some_and(|config| {
                !config.path.is_absolute() || !crate::job::valid_digest(&config.digest)
            })
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        // Do not contact the owner or execute tools when the deployment has
        // supplied a shared/non-private attempt directory.
        crate::job::validate_directory(&self.attempt_dir, "native worker attempt directory")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if std::fs::metadata(&self.attempt_dir)
                .map_err(crate::job::io_error)?
                .permissions()
                .mode()
                & 0o077
                != 0
            {
                return Err(NativeServerHandoffError::InvalidAttempt);
            }
        }
        Ok(endpoint)
    }
}

/// Standalone entry point. TLS trust and identity are deployment-owned
/// RUSTOK_NATIVE_OWNER_CLIENT_CERT_PEM / CLIENT_KEY_PEM / SERVER_CA_PEM /
/// SERVER_DOMAIN. Neither credentials nor DB settings are in a request.
pub async fn run_native_remote_launcher(
    config: NativeRemoteLauncherConfig,
) -> Result<NativeOwnerAdmissionReceipt, NativeServerHandoffError> {
    let endpoint = config.validate()?;
    let job = StaticDistributionJobConfig::load_pinned(
        &config.job_config.path,
        &config.job_config.digest,
    )?;
    let admin = config
        .admin_toolchain
        .as_ref()
        .map(|input| NativeAdminToolchain::load_pinned(&input.path, &input.digest))
        .transpose()?;
    let tls = MutualTlsClientConfig::from_env_prefix("RUSTOK_NATIVE_OWNER")
        .map_err(StaticDistributionJobError::InvalidConfig)?;
    let owner = GrpcNativeBuildOwner::connect_with_tls(
        endpoint,
        &tls,
        Duration::from_secs(config.rpc_timeout_seconds),
    )
    .await?;
    NativeServerHandoff {
        job_dir: &config.attempt_dir,
        config: &job,
        admin_tools: admin.as_ref(),
    }
    .run_remote_release(config.request, &owner)
    .await
}

#[async_trait]
trait RemoteReleaseOwner: ServerOwner {
    async fn prepare(
        &self,
        request: NativeOwnerReleaseRequest,
    ) -> Result<NativeOwnerBundleTicket, NativeServerHandoffError>;
    async fn admit(
        &self,
        request: NativeOwnerAdmitRequest,
    ) -> Result<NativeOwnerAdmissionReceipt, NativeServerHandoffError>;
}
#[async_trait]
impl RemoteReleaseOwner for GrpcNativeBuildOwner {
    async fn prepare(
        &self,
        request: NativeOwnerReleaseRequest,
    ) -> Result<NativeOwnerBundleTicket, NativeServerHandoffError> {
        Ok(self.prepare_bundle(request).await?)
    }
    async fn admit(
        &self,
        request: NativeOwnerAdmitRequest,
    ) -> Result<NativeOwnerAdmissionReceipt, NativeServerHandoffError> {
        Ok(self.admit_bundle(request).await?)
    }
}

impl NativeServerHandoff<'_> {
    /// Explicit external handoff; success is immutable admission evidence,
    /// not installation. Only the actual gRPC client is accepted here.
    pub async fn run_remote_release(
        &self,
        request: NativeRemoteReleaseHandoffRequest,
        owner: &GrpcNativeBuildOwner,
    ) -> Result<NativeOwnerAdmissionReceipt, NativeServerHandoffError> {
        request.validate()?;
        let (server, lease) = self
            .run_server(
                request.server.clone(),
                owner,
                Some(request.expected_worker_id),
            )
            .await?;
        self.drive_remote_bundle(request, server, lease, owner, |ticket| async move {
            Ok(
                publish_remote_native_bundle(&ticket, owner, &self.config.publisher_config_path)
                    .await?,
            )
        })
        .await
    }

    /// Shared remote settlement seam for targeted tests; the production
    /// caller above is the only concrete publisher and rechecks its ticket.
    async fn drive_remote_bundle<P, PF>(
        &self,
        request: NativeRemoteReleaseHandoffRequest,
        server: NativeServerHandoffReceipt,
        mut lease: NativeCandidateLease,
        owner: &impl RemoteReleaseOwner,
        publish: P,
    ) -> Result<NativeOwnerAdmissionReceipt, NativeServerHandoffError>
    where
        P: FnOnce(NativeOwnerBundleTicket) -> PF,
        PF: Future<
            Output = Result<rustok_modules::NativeReleaseBundleReference, NativeServerHandoffError>,
        >,
    {
        request.validate()?;
        if lease.worker_id != request.expected_worker_id
            || server.publication.command.lease_request != request.server.lease_request
            || server.publication.command.publication_id != request.server.publication_id
            || server.publication.command.policy_revision != request.server.policy_revision
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        let release = NativeOwnerReleaseRequest {
            attempt_id: Uuid::new_v4(),
            build_id: lease.build_id,
            publication_id: request.server.publication_id,
            release_request_id: request.release_request_id,
            build_evidence: server.build_evidence,
            test_evidence: server.release_tests,
        };
        let journal = ReleaseJournal::new_remote(
            self.job_dir.to_owned(),
            server.publication.clone(),
            release,
            &lease,
        )?;
        let renew = |observed| owner.renew_work(observed);
        let expected_receipt = &server.publication;
        let expected_worker = request.expected_worker_id;
        let signed = drive_bundle_publication(
            &journal,
            &mut lease,
            &renew,
            |command| async move {
                let ticket = owner.prepare(command.clone()).await?;
                ticket.validate_for(&command)?;
                // Do not sign a different receipt/inventory or a new lease
                // even if the authenticated host supplied a valid ticket.
                if &ticket.payload.publication != expected_receipt
                    || ticket.lease_id != expected_receipt.command.lease_id
                    || ticket.worker_id != expected_worker
                {
                    return Err(NativeServerHandoffError::InvalidAttempt);
                }
                let digest = ticket.payload_digest.clone();
                Ok((ticket, digest))
            },
            publish,
        )
        .await?;
        renew_once(&mut lease, &renew).await?;
        let admitted = with_heartbeat(
            &mut lease,
            &renew,
            HEARTBEAT,
            owner.admit(signed.command.clone()),
        )
        .await?;
        if admitted.request != signed.command.request
            || admitted.bundle != signed.command.bundle
            || admitted.payload_digest != signed.payload_digest
            || admitted.bundle_payload.attempt_id != signed.command.request.attempt_id
            || admitted.bundle_payload.publication != server.publication
            || admitted.bundle_payload.build_evidence != signed.command.request.build_evidence
            || admitted.bundle_payload.test_evidence != signed.command.request.test_evidence
            || crate::job::digest_bytes(&admitted.bundle_payload.encode()?) != signed.payload_digest
        {
            return Err(NativeServerHandoffError::InvalidAttempt);
        }
        Ok(admitted)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
