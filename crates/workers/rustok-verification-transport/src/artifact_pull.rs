//! Isolated read-only registry transport. The listener authenticates a
//! deployment peer and its exact repository before delegating to the OCI
//! worker. The owner receives bounded artifact bytes, never a credential.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use rustok_modules::{
    ArtifactAdmissionLimits, ArtifactPayloadSource, ArtifactRegistry, ModuleArtifactDescriptor,
    ModuleArtifactPackage, ModuleInstallationError, OciArtifactReference,
};
use rustok_worker_transport::{
    PeerCertificateFingerprint, WorkerAdmission, peer_certificate_fingerprint,
};
use serde::Deserialize;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    time::{Instant, timeout_at},
};
use tonic::{
    Request, Response, Status,
    codegen::tokio_stream::wrappers::ReceiverStream,
    transport::{Channel, ClientTlsConfig, Endpoint},
};

use crate::proto::{
    ArtifactPullComplete, ArtifactPullFrame, ArtifactPullHeader, ArtifactPullRequest,
    artifact_pull_frame::Frame, artifact_pull_service_client::ArtifactPullServiceClient,
    artifact_pull_service_server::ArtifactPullService,
};

const CHUNK_BYTES: usize = 64 * 1024;
/// Descriptors are capped at 256 KiB; leave bounded room for protobuf framing.
pub const ARTIFACT_PULL_MESSAGE_BYTES: usize = 512 * 1024;
const CONNECT_DEADLINE: Duration = Duration::from_secs(10);
const PULL_DEADLINE: Duration = Duration::from_secs(360);
const MAX_PEERS: usize = 64;
const MAX_TARGETS_PER_PEER: usize = 256;

type Target = (String, String);

/// Deployment-only peer identity and exact allowed pull destinations. There
/// is no wildcard host, prefix match, client-supplied credential or push RPC.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtifactPullPeerPolicy {
    pub peer_fingerprint: String,
    pub repositories: Vec<ArtifactPullRepository>,
}

/// Registry/repository authorization is transport metadata, independent of
/// the optional OCI publication implementation and its credentials.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ArtifactPullRepository {
    pub registry: String,
    pub repository: String,
}

impl ArtifactPullRepository {
    fn validate(&self) -> Result<(), ModuleInstallationError> {
        // This validates the destination syntax using the owner reference
        // contract. Only the real request's digest is used for a pull.
        OciArtifactReference {
            registry: self.registry.clone(),
            repository: self.repository.clone(),
            digest: format!("sha256:{}", "0".repeat(64)),
        }
        .validate()
        .map_err(Into::into)
    }
}

pub struct ArtifactPullGrpcService {
    registry: Arc<dyn ArtifactRegistry>,
    admission: WorkerAdmission,
    peers: BTreeMap<PeerCertificateFingerprint, BTreeSet<Target>>,
}

impl ArtifactPullGrpcService {
    pub fn new(
        registry: Arc<dyn ArtifactRegistry>,
        admission: WorkerAdmission,
        policies: Vec<ArtifactPullPeerPolicy>,
    ) -> Result<Self, String> {
        if policies.is_empty() || policies.len() > MAX_PEERS {
            return Err("invalid artifact pull peer count".into());
        }
        let mut peers = BTreeMap::new();
        for policy in policies {
            let peer = PeerCertificateFingerprint::parse(policy.peer_fingerprint)?;
            if policy.repositories.is_empty() || policy.repositories.len() > MAX_TARGETS_PER_PEER {
                return Err("invalid artifact pull repository count".into());
            }
            let mut targets = BTreeSet::new();
            for target in policy.repositories {
                target
                    .validate()
                    .map_err(|_| "invalid artifact pull repository")?;
                if target.repository.len() > 512
                    || !targets.insert((target.registry, target.repository))
                {
                    return Err("invalid or duplicated artifact pull repository".into());
                }
            }
            if peers.insert(peer, targets).is_some() {
                return Err("duplicated artifact pull peer".into());
            }
        }
        Ok(Self {
            registry,
            admission,
            peers,
        })
    }

    fn authorize(
        &self,
        peer: &PeerCertificateFingerprint,
        request: &ArtifactPullRequest,
    ) -> Result<(OciArtifactReference, ArtifactAdmissionLimits), Status> {
        let reference = OciArtifactReference {
            registry: request.registry.clone(),
            repository: request.repository.clone(),
            digest: request.digest.clone(),
        };
        reference
            .validate()
            .map_err(|_| Status::invalid_argument("invalid digest-pinned artifact reference"))?;
        let limits = bounded_limits(request.max_descriptor_bytes, request.max_payload_bytes)
            .map_err(|_| Status::invalid_argument("invalid artifact pull bounds"))?;
        if !self.peers.get(peer).is_some_and(|targets| {
            targets.contains(&(reference.registry.clone(), reference.repository.clone()))
        }) {
            return Err(Status::permission_denied(
                "artifact pull destination not authorized",
            ));
        }
        Ok((reference, limits))
    }
}

fn bounded_limits(
    descriptor: u64,
    payload: u64,
) -> Result<ArtifactAdmissionLimits, ModuleInstallationError> {
    let ceiling = ArtifactAdmissionLimits::default();
    if descriptor > ceiling.max_descriptor_bytes || payload > ceiling.max_payload_bytes {
        return Err(ModuleInstallationError::InvalidAdmissionLimits);
    }
    ArtifactAdmissionLimits::new(descriptor, payload)
}

fn unavailable() -> ModuleInstallationError {
    ModuleInstallationError::Registry("authenticated artifact pull failed".into())
}

type PullStream = ReceiverStream<Result<ArtifactPullFrame, Status>>;

#[tonic::async_trait]
impl ArtifactPullService for ArtifactPullGrpcService {
    type FetchStream = PullStream;

    async fn fetch(
        &self,
        request: Request<ArtifactPullRequest>,
    ) -> Result<Response<Self::FetchStream>, Status> {
        let peer = peer_certificate_fingerprint(&request)?;
        let (reference, limits) = self.authorize(&peer, request.get_ref())?;
        let deadline = Instant::now() + PULL_DEADLINE;
        let permit = self.admission.acquire().await?;
        let (header, mut reader, cleanup) = timeout_at(deadline, async {
            let package = self
                .registry
                .fetch(&reference, limits)
                .await
                .map_err(|_| Status::unavailable("artifact registry pull failed"))?;
            prepare_package(package, &reference, limits).await
        })
        .await
        .map_err(|_| Status::deadline_exceeded("artifact pull deadline exceeded"))??;

        let (tx, rx) = mpsc::channel(1);
        tokio::spawn(async move {
            // Hold both the admission permit and file ownership until the
            // complete stream, cancellation, or absolute deadline.
            let _permit = permit;
            let _cleanup = cleanup;
            let result = timeout_at(deadline, async {
                let mut remaining = header.payload_size;
                send(&tx, Frame::Header(header)).await?;
                let mut buffer = vec![0; CHUNK_BYTES];
                while remaining > 0 {
                    let limit = remaining.min(CHUNK_BYTES as u64) as usize;
                    let read = reader
                        .read(&mut buffer[..limit])
                        .await
                        .map_err(|_| Status::unavailable("artifact payload read failed"))?;
                    if read == 0 {
                        return Err(Status::data_loss("artifact payload truncated"));
                    }
                    remaining -= read as u64;
                    send(&tx, Frame::Chunk(buffer[..read].to_vec())).await?;
                }
                if reader
                    .read(&mut buffer[..1])
                    .await
                    .map_err(|_| Status::unavailable("artifact payload read failed"))?
                    != 0
                {
                    return Err(Status::data_loss("artifact payload grew"));
                }
                send(&tx, Frame::Complete(ArtifactPullComplete {})).await
            })
            .await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(status)) => {
                    // The consumer may already have gone away. A missing
                    // terminal frame is always a failure on the owner side.
                    drop(tx.try_send(Err(status)));
                }
                Err(_) => drop(tx.try_send(Err(Status::deadline_exceeded(
                    "artifact pull deadline exceeded",
                )))),
            }
        });
        Ok(Response::new(ReceiverStream::new(rx)))
    }
}

async fn send(
    tx: &mpsc::Sender<Result<ArtifactPullFrame, Status>>,
    frame: Frame,
) -> Result<(), Status> {
    tx.send(Ok(ArtifactPullFrame { frame: Some(frame) }))
        .await
        .map_err(|_| Status::cancelled("artifact pull consumer disconnected"))
}

type PayloadReader = Box<dyn AsyncRead + Send + Unpin>;

async fn prepare_package(
    package: ModuleArtifactPackage,
    reference: &OciArtifactReference,
    limits: ArtifactAdmissionLimits,
) -> Result<
    (
        ArtifactPullHeader,
        PayloadReader,
        Option<tempfile::TempPath>,
    ),
    Status,
> {
    // Take cleanup ownership before any rejection or await.
    let cleanup = match &package.payload {
        ArtifactPayloadSource::TemporaryFile(path) => Some(
            tempfile::TempPath::try_from_path(path.clone())
                .map_err(|_| Status::internal("artifact staging path invalid"))?,
        ),
        ArtifactPayloadSource::Bytes(_) => None,
    };
    if package.reference != *reference {
        return Err(Status::data_loss(
            "artifact registry returned another reference",
        ));
    }
    let descriptor_json = serde_json::to_vec(&package.descriptor)
        .map_err(|_| Status::internal("artifact descriptor encoding failed"))?;
    limits
        .validate_descriptor_size(descriptor_json.len() as u64)
        .map_err(|_| Status::data_loss("artifact descriptor exceeds bound"))?;
    package
        .verify(limits)
        .await
        .map_err(|_| Status::data_loss("artifact package verification failed"))?;
    let (reader, payload_size): (PayloadReader, u64) = match package.payload {
        ArtifactPayloadSource::Bytes(bytes) => {
            let size = bytes.len() as u64;
            (Box::new(std::io::Cursor::new(bytes)), size)
        }
        ArtifactPayloadSource::TemporaryFile(path) => {
            let file = tokio::fs::File::open(path)
                .await
                .map_err(|_| Status::unavailable("artifact staging unavailable"))?;
            let size = file
                .metadata()
                .await
                .map_err(|_| Status::unavailable("artifact staging unavailable"))?
                .len();
            (Box::new(file), size)
        }
    };
    limits
        .validate_payload_size(payload_size)
        .map_err(|_| Status::data_loss("artifact payload exceeds bound"))?;
    if payload_size == 0 {
        return Err(Status::data_loss("artifact payload empty"));
    }
    Ok((
        ArtifactPullHeader {
            registry: reference.registry.clone(),
            repository: reference.repository.clone(),
            digest: reference.digest.clone(),
            descriptor_json,
            media_type: package.media_type,
            payload_size,
        },
        reader,
        cleanup,
    ))
}

/// Owner adapter implementing the existing ArtifactRegistry port. It never
/// reads a registry secret or accepts a remote filesystem path.
pub struct GrpcArtifactRegistry {
    client: ArtifactPullServiceClient<Channel>,
}

impl GrpcArtifactRegistry {
    pub async fn connect_with_tls(
        endpoint: Endpoint,
        tls: ClientTlsConfig,
    ) -> Result<Self, ModuleInstallationError> {
        if endpoint.uri().scheme_str() != Some("https") {
            return Err(unavailable());
        }
        let endpoint = endpoint.tls_config(tls).map_err(|_| unavailable())?;
        let channel = tokio::time::timeout(CONNECT_DEADLINE, endpoint.connect())
            .await
            .map_err(|_| unavailable())?
            .map_err(|_| unavailable())?;
        Ok(Self {
            client: ArtifactPullServiceClient::new(channel)
                .max_decoding_message_size(ARTIFACT_PULL_MESSAGE_BYTES)
                .max_encoding_message_size(ARTIFACT_PULL_MESSAGE_BYTES),
        })
    }
}

#[async_trait::async_trait]
impl ArtifactRegistry for GrpcArtifactRegistry {
    async fn fetch(
        &self,
        reference: &OciArtifactReference,
        limits: ArtifactAdmissionLimits,
    ) -> Result<ModuleArtifactPackage, ModuleInstallationError> {
        reference.validate()?;
        bounded_limits(limits.max_descriptor_bytes, limits.max_payload_bytes)?;
        let mut client = self.client.clone();
        let mut request = Request::new(ArtifactPullRequest {
            registry: reference.registry.clone(),
            repository: reference.repository.clone(),
            digest: reference.digest.clone(),
            max_descriptor_bytes: limits.max_descriptor_bytes,
            max_payload_bytes: limits.max_payload_bytes,
        });
        request.set_timeout(PULL_DEADLINE);
        tokio::time::timeout(PULL_DEADLINE, async {
            let mut stream = client
                .fetch(request)
                .await
                .map_err(|_| unavailable())?
                .into_inner();
            let first = stream
                .message()
                .await
                .map_err(|_| unavailable())?
                .and_then(|frame| frame.frame);
            let Some(Frame::Header(header)) = first else {
                return Err(unavailable());
            };
            let descriptor = validate_header(&header, reference, limits)?;
            let stage = tempfile::Builder::new()
                .prefix("rustok-artifact-pull-")
                .tempfile()
                .map_err(|_| unavailable())?;
            let (file, path) = stage.into_parts();
            let mut file = tokio::fs::File::from_std(file);
            let mut remaining = header.payload_size;
            loop {
                let frame = stream
                    .message()
                    .await
                    .map_err(|_| unavailable())?
                    .and_then(|frame| frame.frame);
                match frame {
                    Some(Frame::Chunk(chunk))
                        if !chunk.is_empty()
                            && chunk.len() <= CHUNK_BYTES
                            && chunk.len() as u64 <= remaining =>
                    {
                        file.write_all(&chunk).await.map_err(|_| unavailable())?;
                        remaining -= chunk.len() as u64;
                    }
                    Some(Frame::Complete(_)) if remaining == 0 => break,
                    _ => return Err(unavailable()),
                }
            }
            if stream.message().await.map_err(|_| unavailable())?.is_some() {
                return Err(unavailable());
            }
            file.flush().await.map_err(|_| unavailable())?;
            drop(file);
            let package = ModuleArtifactPackage {
                reference: reference.clone(),
                descriptor,
                media_type: header.media_type,
                payload: ArtifactPayloadSource::TemporaryFile(path.to_path_buf()),
            };
            package.verify(limits).await?;
            path.keep().map_err(|_| unavailable())?;
            Ok(package)
        })
        .await
        .map_err(|_| unavailable())?
    }
}

fn validate_header(
    header: &ArtifactPullHeader,
    reference: &OciArtifactReference,
    limits: ArtifactAdmissionLimits,
) -> Result<ModuleArtifactDescriptor, ModuleInstallationError> {
    if header.registry != reference.registry
        || header.repository != reference.repository
        || header.digest != reference.digest
    {
        return Err(unavailable());
    }
    limits.validate_descriptor_size(header.descriptor_json.len() as u64)?;
    limits.validate_payload_size(header.payload_size)?;
    if header.payload_size == 0 {
        return Err(ModuleInstallationError::EmptyPayload);
    }
    let descriptor: ModuleArtifactDescriptor =
        serde_json::from_slice(&header.descriptor_json).map_err(|_| unavailable())?;
    descriptor.validate()?;
    if !descriptor
        .payload_kind
        .supports_media_type(&header.media_type)
    {
        return Err(unavailable());
    }
    Ok(descriptor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_modules::{
        MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION, MODULE_ARTIFACT_WASM_COMPONENT_MEDIA_TYPE,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    const TEST_PAYLOAD: &[u8] = b"hello";
    const TEST_PAYLOAD_DIGEST: &str =
        "sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
    fn reference() -> OciArtifactReference {
        OciArtifactReference {
            registry: "registry.example".into(),
            repository: "rustok/approved".into(),
            digest: format!("sha256:{}", "a".repeat(64)),
        }
    }
    fn descriptor() -> ModuleArtifactDescriptor {
        serde_json::from_value(serde_json::json!({
            "schema_version": MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
            "slug": "private_module", "version": "1.0.0",
            "payload_kind": "wasm_component", "module_kind": "optional",
            "runtime_abi": "rustok:module/runtime@1",
            "platform_compatibility": "*", "entrypoint": "module.wasm",
            "artifact_digest": TEST_PAYLOAD_DIGEST
        }))
        .unwrap()
    }
    fn request() -> ArtifactPullRequest {
        let reference = reference();
        let limits = ArtifactAdmissionLimits::default();
        ArtifactPullRequest {
            registry: reference.registry,
            repository: reference.repository,
            digest: reference.digest,
            max_descriptor_bytes: limits.max_descriptor_bytes,
            max_payload_bytes: limits.max_payload_bytes,
        }
    }
    fn header() -> ArtifactPullHeader {
        let reference = reference();
        ArtifactPullHeader {
            registry: reference.registry,
            repository: reference.repository,
            digest: reference.digest,
            descriptor_json: serde_json::to_vec(&descriptor()).unwrap(),
            media_type: MODULE_ARTIFACT_WASM_COMPONENT_MEDIA_TYPE.into(),
            payload_size: TEST_PAYLOAD.len() as u64,
        }
    }
    #[derive(Default)]
    struct RecordingRegistry(AtomicUsize);
    #[async_trait::async_trait]
    impl ArtifactRegistry for RecordingRegistry {
        async fn fetch(
            &self,
            reference: &OciArtifactReference,
            _limits: ArtifactAdmissionLimits,
        ) -> Result<ModuleArtifactPackage, ModuleInstallationError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(ModuleArtifactPackage {
                reference: reference.clone(),
                descriptor: descriptor(),
                media_type: MODULE_ARTIFACT_WASM_COMPONENT_MEDIA_TYPE.into(),
                payload: ArtifactPayloadSource::Bytes(TEST_PAYLOAD.to_vec()),
            })
        }
    }
    fn fingerprint(letter: &str) -> PeerCertificateFingerprint {
        PeerCertificateFingerprint::parse(format!("sha256:{}", letter.repeat(64))).unwrap()
    }
    fn policy() -> ArtifactPullPeerPolicy {
        ArtifactPullPeerPolicy {
            peer_fingerprint: fingerprint("b").as_str().into(),
            repositories: vec![ArtifactPullRepository {
                registry: reference().registry,
                repository: reference().repository,
            }],
        }
    }

    #[tokio::test]
    async fn unknown_peer_malformed_reference_wrong_repository_and_inflated_limits_fail_before_registry()
     {
        let registry = Arc::new(RecordingRegistry::default());
        let service = ArtifactPullGrpcService::new(
            registry.clone(),
            WorkerAdmission::new(1, Duration::from_millis(5)).unwrap(),
            vec![policy()],
        )
        .unwrap();
        let allowed = fingerprint("b");
        assert!(service.authorize(&allowed, &request()).is_ok());
        assert_eq!(
            service
                .authorize(&fingerprint("c"), &request())
                .unwrap_err()
                .code(),
            tonic::Code::PermissionDenied
        );
        let mut wrong = request();
        wrong.repository.push_str("/sub");
        assert_eq!(
            service.authorize(&allowed, &wrong).unwrap_err().code(),
            tonic::Code::PermissionDenied
        );
        let mut wrong = request();
        wrong.registry = "user@registry.example".into();
        assert_eq!(
            service.authorize(&allowed, &wrong).unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
        let mut wrong = request();
        wrong.digest = "latest".into();
        assert_eq!(
            service.authorize(&allowed, &wrong).unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
        let mut wrong = request();
        wrong.max_payload_bytes += 1;
        assert_eq!(
            service.authorize(&allowed, &wrong).unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
        assert_eq!(
            service
                .fetch(Request::new(request()))
                .await
                .unwrap_err()
                .code(),
            tonic::Code::Unauthenticated
        );
        assert_eq!(registry.0.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn peer_policy_rejects_duplicates_and_invalid_authority() {
        let registry = Arc::new(RecordingRegistry::default());
        let admission = WorkerAdmission::new(1, Duration::from_millis(5)).unwrap();
        assert!(
            ArtifactPullGrpcService::new(
                registry.clone(),
                admission.clone(),
                vec![policy(), policy()]
            )
            .is_err()
        );
        let mut duplicated = policy();
        duplicated
            .repositories
            .push(duplicated.repositories[0].clone());
        assert!(
            ArtifactPullGrpcService::new(registry.clone(), admission.clone(), vec![duplicated])
                .is_err()
        );
        let mut malformed = policy();
        malformed.repositories[0].registry = "registry.example?other".into();
        assert!(ArtifactPullGrpcService::new(registry, admission, vec![malformed]).is_err());
    }

    #[tokio::test]
    async fn worker_removes_staging_on_rejected_identity() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let (mut file, path) = file.keep().unwrap();
        use std::io::Write;
        file.write_all(TEST_PAYLOAD).unwrap();
        drop(file);
        let mut wrong = reference();
        wrong.repository = "rustok/other".into();
        let package = ModuleArtifactPackage {
            reference: wrong,
            descriptor: descriptor(),
            media_type: MODULE_ARTIFACT_WASM_COMPONENT_MEDIA_TYPE.into(),
            payload: ArtifactPayloadSource::TemporaryFile(path.clone()),
        };
        assert!(
            prepare_package(package, &reference(), ArtifactAdmissionLimits::default())
                .await
                .is_err()
        );
        assert!(!path.exists());
    }

    // Exercise the actual streaming client with intentionally adversarial
    // framing, independent of TLS identity tests on the mounted fixture.
    struct ScriptedService(Vec<ArtifactPullFrame>);
    #[tonic::async_trait]
    impl ArtifactPullService for ScriptedService {
        type FetchStream = PullStream;
        async fn fetch(
            &self,
            _request: Request<ArtifactPullRequest>,
        ) -> Result<Response<Self::FetchStream>, Status> {
            let (tx, rx) = mpsc::channel(self.0.len().max(1));
            for frame in &self.0 {
                tx.send(Ok(frame.clone())).await.unwrap();
            }
            Ok(Response::new(ReceiverStream::new(rx)))
        }
    }
    fn frame(frame: Frame) -> ArtifactPullFrame {
        ArtifactPullFrame { frame: Some(frame) }
    }
    async fn fetch_script(
        frames: Vec<ArtifactPullFrame>,
    ) -> Result<ModuleArtifactPackage, ModuleInstallationError> {
        use crate::proto::artifact_pull_service_server::ArtifactPullServiceServer;
        use std::{
            pin::Pin,
            task::{Context, Poll},
        };
        use tonic::codegen::tokio_stream::Stream;
        struct Incoming(tokio::net::TcpListener);
        impl Stream for Incoming {
            type Item = std::io::Result<tokio::net::TcpStream>;
            fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
                self.0
                    .poll_accept(cx)
                    .map(|result| Some(result.map(|(stream, _)| stream)))
            }
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(
            tonic::transport::Server::builder()
                .add_service(ArtifactPullServiceServer::new(ScriptedService(frames)))
                .serve_with_incoming(Incoming(listener)),
        );
        let channel = Endpoint::from_shared(format!("http://{address}"))
            .unwrap()
            .connect()
            .await
            .unwrap();
        let registry = GrpcArtifactRegistry {
            client: ArtifactPullServiceClient::new(channel),
        };
        let result = registry
            .fetch(&reference(), ArtifactAdmissionLimits::default())
            .await;
        task.abort();
        result
    }

    #[tokio::test]
    async fn stream_requires_exact_identity_length_digest_terminal_and_eof() {
        let first = frame(Frame::Header(header()));
        let body = frame(Frame::Chunk(TEST_PAYLOAD.to_vec()));
        let done = frame(Frame::Complete(ArtifactPullComplete {}));
        let package = fetch_script(vec![first.clone(), body.clone(), done.clone()])
            .await
            .unwrap();
        let ArtifactPayloadSource::TemporaryFile(path) = package.payload else {
            panic!("expected local staged file")
        };
        assert_eq!(tokio::fs::read(&path).await.unwrap(), TEST_PAYLOAD);
        tokio::fs::remove_file(path).await.unwrap();

        let mut wrong = header();
        wrong.repository.push_str("/other");
        let mut large = header();
        large.payload_size = ArtifactAdmissionLimits::default().max_payload_bytes + 1;
        let mut media = header();
        media.media_type = "application/octet-stream".into();
        for frames in [
            vec![frame(Frame::Header(wrong)), body.clone(), done.clone()],
            vec![frame(Frame::Header(large)), body.clone(), done.clone()],
            vec![frame(Frame::Header(media)), body.clone(), done.clone()],
            vec![first.clone(), body.clone()], // exact bytes, no completion
            vec![first.clone(), done.clone()], // premature completion
            vec![
                first.clone(),
                frame(Frame::Chunk(b"helloo".to_vec())),
                done.clone(),
            ],
            vec![
                first.clone(),
                frame(Frame::Chunk(b"HELLO".to_vec())),
                done.clone(),
            ],
            vec![first.clone(), first.clone(), body.clone(), done.clone()],
            vec![first.clone(), body.clone(), done.clone(), done.clone()],
            vec![
                first.clone(),
                frame(Frame::Chunk(vec![])),
                body.clone(),
                done.clone(),
            ],
        ] {
            assert!(fetch_script(frames).await.is_err());
        }
    }
}
