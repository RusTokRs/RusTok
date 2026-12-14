use std::{sync::Arc, time::Duration};

use rustok_artifact_node_controller::ArtifactNodeControllerConfig;
use rustok_artifact_node_transport::{ArtifactNodeGrpcService, NativeDistributionAgentGrpcService};
use rustok_modules::ModuleControlPlane;
use rustok_worker_transport::{MutualTlsListenerConfig, WorkerAdmission, shutdown_signal};
use sea_orm::{ConnectOptions, Database};

const LISTENER_PREFIX: &str = "RUSTOK_ARTIFACT_NODE_CONTROLLER";
const DATABASE_CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = ArtifactNodeControllerConfig::from_environment()?;
    let listener = MutualTlsListenerConfig::from_env_prefix(
        LISTENER_PREFIX,
        MutualTlsListenerConfig::STANDARD_MESSAGE_SIZE_CEILING,
    )?;
    let admission = WorkerAdmission::from_listener(&listener)?;
    let installer_service = config
        .installer_identity
        .map(|identity| identity.into_service(admission.clone()))
        .transpose()?
        .map(|service| service.into_tonic_service(listener.max_message_size));
    let modules = if let Some(url) = config.database_url {
        let mut options = ConnectOptions::new(url);
        options.sqlx_logging(false);
        options.connect_timeout(DATABASE_CONNECT_TIMEOUT);
        Some(ModuleControlPlane::new(Database::connect(options).await?))
    } else {
        None
    };
    let service =
        config
            .agent_authenticator
            .zip(modules.as_ref())
            .map(|(authenticator, modules)| {
                ArtifactNodeGrpcService::new(
                    Arc::new(modules.artifact_node_agent()),
                    authenticator,
                    admission.clone(),
                )
                .into_tonic_service()
            });
    let native_service =
        config
            .native_agent_authenticator
            .zip(modules.as_ref())
            .map(|(authenticator, modules)| {
                NativeDistributionAgentGrpcService::new(
                    Arc::new(modules.static_distribution_agent()),
                    authenticator,
                    admission,
                )
                .into_tonic_service(listener.max_message_size)
            });

    listener
        .server()?
        .concurrency_limit_per_connection(listener.concurrency_limit)
        .timeout(listener.request_timeout)
        .add_optional_service(service)
        .add_optional_service(native_service)
        .add_optional_service(installer_service)
        .serve_with_shutdown(listener.address, shutdown_signal())
        .await?;
    Ok(())
}
