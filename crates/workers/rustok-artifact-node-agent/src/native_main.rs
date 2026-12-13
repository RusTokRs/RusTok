use rustok_artifact_node_agent::{NativeRolePreparer, NativeRolePreparerConfig};
use rustok_modules::ModuleReconciliationPhase;
use rustok_runtime::resolve_instance_layout_from_environment;
use rustok_worker_transport::{MutualTlsClientConfig, shutdown_signal};

const CONTROLLER_TLS_PREFIX: &str = "RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER";

pub(super) async fn run(
    startup_probe: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if startup_probe && !cfg!(any(target_os = "linux", windows)) {
        return Err("native startup probing requires Linux or Windows".into());
    }
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .try_init()?;
    let root = std::env::var("RUSTOK_INSTANCE_ROOT")?;
    if root.is_empty() || root.trim() != root {
        return Err("RUSTOK_INSTANCE_ROOT must explicitly identify the prepared instance".into());
    }
    let config = NativeRolePreparerConfig::from_environment()?;
    let layout = resolve_instance_layout_from_environment()?;
    let tls = MutualTlsClientConfig::from_env_prefix(CONTROLLER_TLS_PREFIX)?;
    let mut preparer = NativeRolePreparer::connect(
        config.controller_endpoint,
        tls.tls_config(),
        config.node_id,
        layout,
    )
    .await?
    .with_startup_probe(startup_probe);
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    let mut timer = tokio::time::interval(config.poll_interval);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break,
            _ = timer.tick() => {}
        }
        match preparer.prepare_next().await {
            Ok(Some(receipt)) if receipt.phase == ModuleReconciliationPhase::Failed => {
                tracing::warn!("owner recorded the native preparation failure");
            }
            Ok(Some(_)) => tracing::info!("owner recorded native role preparation"),
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "native preparation was not acknowledged"),
        }
    }
    Ok(())
}
