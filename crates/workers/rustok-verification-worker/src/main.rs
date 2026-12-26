use std::sync::Arc;

use rustok_verification_transport::proto::verification_service_server::VerificationServiceServer;
use rustok_verification_worker::{
    CosignExecutionEnvironment, CosignTrustVerifier, MutualTlsListenerConfig,
    VerificationGrpcService, VerificationPolicy, VerificationRouter,
};
use rustok_worker_transport::{WorkerAdmission, shutdown_signal};
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = MutualTlsListenerConfig::from_env_prefix(
        "RUSTOK_VERIFICATION",
        MutualTlsListenerConfig::STANDARD_MESSAGE_SIZE_CEILING,
    )?;
    let policies: Vec<VerificationPolicy> =
        serde_json::from_str(&std::env::var("RUSTOK_VERIFICATION_POLICIES_JSON")?)?;
    let cosign_program = std::path::PathBuf::from(std::env::var("RUSTOK_COSIGN_PROGRAM")?);
    let cosign_digest = std::env::var("RUSTOK_COSIGN_PROGRAM_DIGEST")?;
    let environment = CosignExecutionEnvironment::from_deployment()?;
    let worker = Arc::new(VerificationRouter::new(policies, |policy| {
        CosignTrustVerifier::new(
            policy,
            cosign_program.clone(),
            cosign_digest.clone(),
            listener.request_timeout,
            environment.clone(),
        )
    })?);
    let admission = WorkerAdmission::from_listener(&listener)?;
    listener
        .server()?
        .concurrency_limit_per_connection(listener.concurrency_limit)
        .timeout(listener.request_timeout)
        .add_service(
            VerificationServiceServer::new(VerificationGrpcService::new(worker, admission))
                .max_decoding_message_size(listener.max_message_size)
                .max_encoding_message_size(listener.max_message_size),
        )
        .serve_with_shutdown(listener.address, shutdown_signal())
        .await?;
    Ok(())
}
