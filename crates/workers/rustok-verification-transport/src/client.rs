use async_trait::async_trait;
use rustok_modules::{
    TrustVerificationDecision, TrustVerificationError, TrustVerificationRequest, TrustVerifier,
};
use std::time::Duration;
use tonic::Request;
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};

use crate::proto::verification_service_client::VerificationServiceClient;
use crate::proto::{ReadinessRequest, VerifyRequest};

const CONNECT_DEADLINE: Duration = Duration::from_secs(10);
const READINESS_DEADLINE: Duration = Duration::from_secs(5);
// The worker can run several verification tools and wait for admission.
// Leave room for these bounded operations, but never wait indefinitely.
const VERIFICATION_DEADLINE: Duration = Duration::from_secs(120);

/// Owner-side adapter. Any connection, deadline, protocol, or worker error is
/// returned to `ModuleInstaller`, which rejects admission without a fallback.
pub struct GrpcTrustVerifier {
    client: VerificationServiceClient<Channel>,
    readiness_deadline: Duration,
    verification_deadline: Duration,
}

impl std::fmt::Debug for GrpcTrustVerifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrpcTrustVerifier").finish_non_exhaustive()
    }
}

impl GrpcTrustVerifier {
    pub fn from_channel(channel: Channel) -> Self {
        Self {
            client: VerificationServiceClient::new(channel),
            readiness_deadline: READINESS_DEADLINE,
            verification_deadline: VERIFICATION_DEADLINE,
        }
    }

    pub async fn connect(endpoint: Endpoint) -> Result<Self, String> {
        let channel = tokio::time::timeout(CONNECT_DEADLINE, endpoint.connect())
            .await
            .map_err(|_| "verification worker connection deadline exceeded".to_string())?
            .map_err(|error| error.to_string())?;
        Ok(Self::from_channel(channel))
    }

    /// Connect to a worker that requires mutual TLS. The deployment host owns
    /// the client identity, trust root, and expected server domain.
    pub async fn connect_with_tls(
        endpoint: Endpoint,
        tls_config: ClientTlsConfig,
    ) -> Result<Self, String> {
        Self::connect(
            endpoint
                .tls_config(tls_config)
                .map_err(|error| error.to_string())?,
        )
        .await
    }

    /// Performs the worker's mTLS-protected readiness probe. Deployment
    /// supervisors can use it to wait for a fully validated worker before
    /// sending admission traffic.
    pub async fn check_readiness(&self) -> Result<(), String> {
        let mut client = self.client.clone();
        let mut request = Request::new(ReadinessRequest {});
        request.set_timeout(self.readiness_deadline);
        let response = tokio::time::timeout(self.readiness_deadline, client.get_readiness(request))
            .await
            .map_err(|_| "verification worker readiness deadline exceeded".to_string())?
            .map_err(|error| error.to_string())?
            .into_inner();
        if response.ready {
            Ok(())
        } else {
            Err("verification worker reported not ready".to_string())
        }
    }
}

#[async_trait]
impl TrustVerifier for GrpcTrustVerifier {
    async fn verify(
        &self,
        request: TrustVerificationRequest,
    ) -> Result<TrustVerificationDecision, TrustVerificationError> {
        let payload = serde_json::to_vec(&request).map_err(|_| {
            TrustVerificationError::InvalidRequest(
                "verification request could not be encoded".into(),
            )
        })?;
        // Clone the lightweight HTTP/2 client per call. WorkerAdmission
        // owns the process-wide concurrency limit; a slow Verify RPC must
        // not monopolize a client-side mutex or block readiness.
        let mut client = self.client.clone();
        let mut request = Request::new(VerifyRequest {
            trust_verification_request_json: payload,
        });
        request.set_timeout(self.verification_deadline);
        let response = tokio::time::timeout(self.verification_deadline, client.verify(request))
            .await
            .map_err(|_| {
                TrustVerificationError::Unavailable(
                    "verification worker request deadline exceeded".into(),
                )
            })?
            .map_err(map_verify_status)?
            .into_inner();
        serde_json::from_slice(&response.trust_verification_decision_json).map_err(|_| {
            TrustVerificationError::Unavailable("verification response JSON is invalid".into())
        })
    }
}

fn map_verify_status(status: tonic::Status) -> TrustVerificationError {
    match status.code() {
        tonic::Code::InvalidArgument | tonic::Code::FailedPrecondition => {
            TrustVerificationError::InvalidRequest("verification request was rejected".into())
        }
        _ => TrustVerificationError::Unavailable("trust verification RPC is unavailable".into()),
    }
}

#[cfg(test)]
mod client_tests {
    use super::*;
    use crate::proto::verification_service_server::{
        VerificationService, VerificationServiceServer,
    };
    use crate::proto::{ReadinessResponse, VerifyResponse};
    use std::pin::Pin;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::task::{Context, Poll};
    use tokio::{
        net::{TcpListener, TcpStream},
        sync::Notify,
    };
    use tonic::{Response, Status, codegen::tokio_stream::Stream, transport::Server};

    struct Incoming(TcpListener);

    impl Stream for Incoming {
        type Item = std::io::Result<TcpStream>;

        fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            self.0
                .poll_accept(cx)
                .map(|result| Some(result.map(|(stream, _)| stream)))
        }
    }

    struct StalledWorker {
        entered: Arc<Notify>,
        stall_readiness: Arc<AtomicBool>,
    }

    #[tonic::async_trait]
    impl VerificationService for StalledWorker {
        async fn get_readiness(
            &self,
            request: Request<ReadinessRequest>,
        ) -> Result<Response<ReadinessResponse>, Status> {
            assert!(request.metadata().get("grpc-timeout").is_some());
            if self.stall_readiness.load(Ordering::SeqCst) {
                std::future::pending().await
            } else {
                Ok(Response::new(ReadinessResponse { ready: true }))
            }
        }

        async fn verify(
            &self,
            request: Request<VerifyRequest>,
        ) -> Result<Response<VerifyResponse>, Status> {
            assert!(request.metadata().get("grpc-timeout").is_some());
            self.entered.notify_one();
            std::future::pending().await
        }
    }

    fn request() -> TrustVerificationRequest {
        serde_json::from_value(serde_json::json!({
            "reference": {"registry":"ghcr.io","repository":"rustok/test","digest":"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"},
            "descriptor": {"schema_version": rustok_modules::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,"slug":"test_pkg","version":"1.0.0","payload_kind":"wasm_component","module_kind":"optional","runtime_abi":"rustok:module/runtime@1","platform_compatibility":"*","entrypoint":"test.wasm","artifact_digest":"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"},
            "trust_policy_revision":1, "capability_policy_revision":2,
            "expected_alloy_workspace_provenance":null,
        })).unwrap()
    }

    #[tokio::test]
    async fn stalled_verification_is_bounded_and_does_not_block_readiness() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let entered = Arc::new(Notify::new());
        let stall_readiness = Arc::new(AtomicBool::new(false));
        let service = StalledWorker {
            entered: entered.clone(),
            stall_readiness: stall_readiness.clone(),
        };
        let server = tokio::spawn(async move {
            Server::builder()
                .add_service(VerificationServiceServer::new(service))
                .serve_with_incoming(Incoming(listener))
                .await
                .unwrap();
        });
        let channel = Endpoint::from_shared(format!("http://{address}"))
            .unwrap()
            .connect()
            .await
            .unwrap();
        let verifier = Arc::new(GrpcTrustVerifier {
            client: VerificationServiceClient::new(channel),
            readiness_deadline: Duration::from_millis(300),
            verification_deadline: Duration::from_secs(1),
        });
        let worker = verifier.clone();
        let verify = tokio::spawn(async move { worker.verify(request()).await });
        tokio::time::timeout(Duration::from_secs(2), entered.notified())
            .await
            .unwrap();
        verifier.check_readiness().await.unwrap();
        assert!(
            !verify.is_finished(),
            "readiness waited for the stalled verification"
        );
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), verify)
                .await
                .unwrap()
                .unwrap(),
            Err(TrustVerificationError::Unavailable(_))
        ));
        stall_readiness.store(true, Ordering::SeqCst);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), verifier.check_readiness())
                .await
                .unwrap()
                .is_err()
        );
        stall_readiness.store(false, Ordering::SeqCst);
        verifier.check_readiness().await.unwrap();
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
    }
    #[test]
    fn rpc_rejection_and_infrastructure_failure_are_distinct() {
        for status in [
            tonic::Status::invalid_argument("internal"),
            tonic::Status::failed_precondition("internal"),
        ] {
            assert!(matches!(
                map_verify_status(status),
                TrustVerificationError::InvalidRequest(_)
            ));
        }
        for status in [
            tonic::Status::unavailable("internal"),
            tonic::Status::deadline_exceeded("internal"),
            tonic::Status::resource_exhausted("internal"),
        ] {
            assert!(matches!(
                map_verify_status(status),
                TrustVerificationError::Unavailable(_)
            ));
        }
    }
}
