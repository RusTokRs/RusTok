use std::{collections::BTreeSet, time::Duration};

use chrono::Utc;
use rustok_modules::{OperationsToolReleasePayload, VerifiedOperationsToolRelease};
use rustok_worker_transport::{
    MutualTlsClientConfig, PeerCertificateFingerprint, WorkerAdmission,
    peer_certificate_fingerprint,
};
use tonic::{Request, Response, Status, transport::Endpoint};
use uuid::Uuid;

use crate::proto::{
    ProbeInstallerControllerIdentityRequest, ProbeInstallerControllerIdentityResponse,
    installer_controller_identity_service_client::InstallerControllerIdentityServiceClient,
    installer_controller_identity_service_server::{
        InstallerControllerIdentityService, InstallerControllerIdentityServiceServer,
    },
};

const PROTOCOL_REVISION: u32 = 1;
const MAX_MESSAGE_SIZE: usize = 4096;
const MAX_INSTALLER_IDENTITIES: usize = 64;
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// A deployment-owned mTLS client for the independently provisioned controller.
#[derive(Clone)]
pub struct GrpcInstallerController {
    endpoint: Endpoint,
}

impl GrpcInstallerController {
    pub fn new(uri: String, tls: &MutualTlsClientConfig) -> Result<Self, String> {
        tls.validate()?;
        let endpoint = Endpoint::from_shared(uri)
            .map_err(|_| "invalid installer controller endpoint".to_owned())?;
        let uri = endpoint.uri();
        if uri.scheme_str() != Some("https")
            || uri
                .authority()
                .is_none_or(|authority| authority.as_str().contains('@'))
            || (uri.path() != "" && uri.path() != "/")
            || uri.query().is_some()
        {
            return Err("installer controller endpoint must be an HTTPS origin".into());
        }
        let endpoint = endpoint
            .connect_timeout(PROBE_TIMEOUT)
            .timeout(PROBE_TIMEOUT)
            .tls_config(tls.tls_config())
            .map_err(|_| "invalid installer controller TLS configuration".to_owned())?;
        Ok(Self { endpoint })
    }

    pub async fn verify_identity(
        &self,
        expected: &OperationsToolReleasePayload,
    ) -> Result<(), String> {
        let nonce = Uuid::new_v4();
        let actual = tokio::time::timeout(PROBE_TIMEOUT, async {
            let channel = self
                .endpoint
                .connect()
                .await
                .map_err(|_| "could not authenticate the installer controller".to_owned())?;
            let mut client = InstallerControllerIdentityServiceClient::new(channel)
                .max_decoding_message_size(MAX_MESSAGE_SIZE)
                .max_encoding_message_size(MAX_MESSAGE_SIZE);
            let mut request = Request::new(ProbeInstallerControllerIdentityRequest {
                protocol_revision: PROTOCOL_REVISION,
                nonce: nonce.to_string(),
            });
            request.set_timeout(PROBE_TIMEOUT);
            client
                .probe_identity(request)
                .await
                .map(Response::into_inner)
                .map_err(|status| {
                    format!("installer controller identity denied ({})", status.code())
                })
        })
        .await
        .map_err(|_| "installer controller identity probe timed out".to_owned())??;
        if actual != identity_response(expected, nonce) {
            return Err(
                "installer controller identity differs from the verified operations release".into(),
            );
        }
        Ok(())
    }
}

/// This read-only service has no owner database or rollout port. Provisioning
/// verifies the running controller image before exposing the signed identity.
pub struct InstallerControllerIdentityGrpcService {
    release: VerifiedOperationsToolRelease,
    peers: BTreeSet<PeerCertificateFingerprint>,
    admission: WorkerAdmission,
}

impl InstallerControllerIdentityGrpcService {
    pub fn new(
        release: VerifiedOperationsToolRelease,
        peers: Vec<PeerCertificateFingerprint>,
        admission: WorkerAdmission,
    ) -> Result<Self, String> {
        let peer_count = peers.len();
        let peers = peers.into_iter().collect::<BTreeSet<_>>();
        if peer_count == 0 || peer_count > MAX_INSTALLER_IDENTITIES || peers.len() != peer_count {
            return Err(
                "installer identity service requires 1 to 64 distinct certificate fingerprints"
                    .into(),
            );
        }
        if release.payload().release_id.is_nil() || release.payload().expires_at <= Utc::now() {
            return Err("installer identity service requires a valid operations release".into());
        }
        Ok(Self {
            release,
            peers,
            admission,
        })
    }

    pub fn into_tonic_service(
        self,
        configured_max: usize,
    ) -> InstallerControllerIdentityServiceServer<Self> {
        let max = configured_max.min(MAX_MESSAGE_SIZE);
        InstallerControllerIdentityServiceServer::new(self)
            .max_decoding_message_size(max)
            .max_encoding_message_size(max)
    }
}

#[tonic::async_trait]
impl InstallerControllerIdentityService for InstallerControllerIdentityGrpcService {
    async fn probe_identity(
        &self,
        request: Request<ProbeInstallerControllerIdentityRequest>,
    ) -> Result<Response<ProbeInstallerControllerIdentityResponse>, Status> {
        let peer = peer_certificate_fingerprint(&request)?;
        if !self.peers.contains(&peer) {
            return Err(Status::permission_denied(
                "mTLS peer is not an authorized installer",
            ));
        }
        let _permit = self.admission.acquire().await?;
        let request = request.into_inner();
        if request.protocol_revision != PROTOCOL_REVISION {
            return Err(Status::failed_precondition(
                "installer controller identity protocol is incompatible",
            ));
        }
        let nonce = Uuid::parse_str(&request.nonce)
            .ok()
            .filter(|nonce| !nonce.is_nil() && nonce.to_string() == request.nonce)
            .ok_or_else(|| {
                Status::invalid_argument(
                    "installer identity probe requires a canonical non-nil nonce",
                )
            })?;
        let release = self.release.payload();
        if release.expires_at <= Utc::now() {
            return Err(Status::failed_precondition("operations release expired"));
        }
        Ok(Response::new(identity_response(release, nonce)))
    }
}

fn identity_response(
    release: &OperationsToolReleasePayload,
    nonce: Uuid,
) -> ProbeInstallerControllerIdentityResponse {
    ProbeInstallerControllerIdentityResponse {
        protocol_revision: PROTOCOL_REVISION,
        nonce: nonce.to_string(),
        release_id: release.release_id.to_string(),
        operations_protocol_revision: release.protocol_revision,
        package_digest: release.package_digest.clone(),
        controller_digest: release.controller_digest.clone(),
        reconciler_digest: release.reconciler_digest.clone(),
        agent_digest: release.agent_digest.clone(),
        signer_key_digest: release.signer_key_digest.clone(),
        release_version: release.version.clone(),
        issued_at: release
            .issued_at
            .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
        expires_at: release
            .expires_at
            .to_rfc3339_opts(chrono::SecondsFormat::Nanos, true),
        release_contract: release.contract.clone(),
    }
}
