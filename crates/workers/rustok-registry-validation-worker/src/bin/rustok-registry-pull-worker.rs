//! Read-only, independently deployed credential boundary for initial
//! artifact admission. It has no database, CAS, publication or signing
//! configuration; only a deployment-pinned pull broker and mTLS listener.
use std::{path::PathBuf, sync::Arc, time::Duration};

use rustok_build_publication::CommandRegistryCredentialBroker;
use rustok_modules::{
    ArtifactAdmissionLimits, ArtifactPayloadSource, ArtifactRegistry, ModuleArtifactPackage,
    ModuleInstallationError, OciArtifactPublicationTarget, OciArtifactReference,
    OciDistributionArtifactRegistry,
};
use rustok_verification_transport::{
    ArtifactPullGrpcService, ArtifactPullPeerPolicy, artifact_pull::ARTIFACT_PULL_MESSAGE_BYTES,
    proto::artifact_pull_service_server::ArtifactPullServiceServer,
};
use rustok_worker_transport::{MutualTlsListenerConfig, WorkerAdmission, shutdown_signal};

struct PullRegistry {
    credentials: CommandRegistryCredentialBroker,
}

fn unavailable() -> ModuleInstallationError {
    ModuleInstallationError::Registry("private artifact registry pull unavailable".into())
}

#[async_trait::async_trait]
impl ArtifactRegistry for PullRegistry {
    async fn fetch(
        &self,
        reference: &OciArtifactReference,
        limits: ArtifactAdmissionLimits,
    ) -> Result<ModuleArtifactPackage, ModuleInstallationError> {
        reference.validate()?;
        limits.validate()?;
        let target = OciArtifactPublicationTarget {
            registry: reference.registry.clone(),
            repository: reference.repository.clone(),
        };
        // The OCI transport caps artifact admission at 300 seconds. A pull
        // lease must cover that complete window with margin; no cached
        // registry client survives the request.
        let lease = self
            .credentials
            .acquire_pull(&target, Duration::from_secs(360))
            .await
            .map_err(|_| unavailable())?;
        lease
            .ensure_valid_for(Duration::from_secs(300))
            .map_err(|_| unavailable())?;
        let auth = lease
            .registry_auth_for(&target)
            .map_err(|_| unavailable())?;
        let registry = OciDistributionArtifactRegistry::strict(auth).map_err(|_| unavailable())?;
        let package = registry
            .fetch(reference, limits)
            .await
            .map_err(|_| unavailable())?;
        if lease.ensure_valid().is_err() {
            if let ArtifactPayloadSource::TemporaryFile(path) = package.payload
                && let Err(error) = std::fs::remove_file(path)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("Could not remove expired pull staging file");
            }
            return Err(unavailable());
        }
        Ok(package)
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Validate every deployment input before binding a listener. Neither the
    // validation queue's publication credentials nor Cosign/KMS inputs are
    // consulted by this separate process.
    if std::env::var("RUSTOK_INSTANCE_ROOT")?.trim().is_empty() {
        return Err("registry pull requires an explicit instance root".into());
    }
    let layout = rustok_runtime::resolve_instance_layout_from_environment()?;
    let broker = layout.resolve_relative(PathBuf::from(std::env::var(
        "RUSTOK_REGISTRY_PULL_CREDENTIAL_BROKER",
    )?))?;
    let credentials = CommandRegistryCredentialBroker::new(
        broker,
        std::env::var("RUSTOK_REGISTRY_PULL_CREDENTIAL_BROKER_DIGEST")?,
    )?;
    let listener = MutualTlsListenerConfig::from_env_prefix(
        "RUSTOK_REGISTRY_PULL",
        ARTIFACT_PULL_MESSAGE_BYTES,
    )?;
    if listener.max_message_size != ARTIFACT_PULL_MESSAGE_BYTES || listener.concurrency_limit > 8 {
        return Err(
            "registry pull requires 512 KiB frames and at most eight concurrent requests".into(),
        );
    }
    let policy = std::env::var("RUSTOK_REGISTRY_PULL_PEER_POLICY_JSON")?;
    if policy.len() > 1024 * 1024 {
        return Err("registry pull peer policy exceeds bound".into());
    }
    let policies: Vec<ArtifactPullPeerPolicy> = serde_json::from_str(&policy)?;
    let admission = WorkerAdmission::from_listener(&listener)?;
    let service =
        ArtifactPullGrpcService::new(Arc::new(PullRegistry { credentials }), admission, policies)?;
    listener
        .server()?
        .concurrency_limit_per_connection(listener.concurrency_limit)
        .timeout(listener.request_timeout)
        .add_service(
            ArtifactPullServiceServer::new(service)
                .max_decoding_message_size(listener.max_message_size)
                .max_encoding_message_size(listener.max_message_size),
        )
        .serve_with_shutdown(listener.address, shutdown_signal())
        .await?;
    Ok(())
}
