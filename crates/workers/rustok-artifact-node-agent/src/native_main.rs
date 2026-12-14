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
    init_tracing()?;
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

fn init_tracing() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .try_init()?;
    Ok(())
}

#[cfg(any(target_os = "linux", windows))]
pub(super) async fn run_local_first_install() -> Result<(), Box<dyn std::error::Error + Send + Sync>>
{
    use rustok_artifact_node_agent::{
        NativeDrainReporter, NativeReadinessObserver, NativeServingHandoff,
    };
    use std::{collections::BTreeMap, io::Read, net::Ipv4Addr, path::PathBuf, time::Duration};
    use tokio::{
        net::TcpListener,
        time::{Instant, timeout_at},
    };

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct FirstInstallConfig {
        child_port: u16,
        ingress_port: u16,
        #[serde(default)]
        maintenance_drain: bool,
        environment: BTreeMap<String, String>,
    }

    init_tracing()?;
    if std::env::var("RUSTOK_INSTANCE_ROOT")?.trim().is_empty() {
        return Err("native first install requires its explicit prepared instance root".into());
    }
    let path = PathBuf::from(
        std::env::var_os("RUSTOK_ARTIFACT_NODE_AGENT_FIRST_INSTALL_CONFIG")
            .ok_or("native first-install config is required")?,
    );
    if !path.is_absolute() || !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
        return Err("native first-install config must be an absolute regular file".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(65537)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err("native first-install config exceeds its size limit".into());
    }
    let first: FirstInstallConfig =
        serde_json::from_slice(&bytes).map_err(|_| "invalid native first-install config")?;
    if first.child_port == 0 || first.ingress_port == 0 || first.child_port == first.ingress_port {
        return Err("native first install needs two distinct nonzero loopback ports".into());
    }
    let config = NativeRolePreparerConfig::from_environment()?;
    let layout = resolve_instance_layout_from_environment()?;
    let tls = MutualTlsClientConfig::from_env_prefix(CONTROLLER_TLS_PREFIX)?;
    let mut preparer = NativeRolePreparer::connect(
        config.controller_endpoint.clone(),
        tls.tls_config(),
        config.node_id,
        layout.clone(),
    )
    .await?;
    let drain_tls = first
        .maintenance_drain
        .then(|| {
            MutualTlsClientConfig::from_env_prefix("RUSTOK_ARTIFACT_NODE_AGENT_DRAIN_CONTROLLER")
        })
        .transpose()?;
    let mut observer = NativeReadinessObserver::connect(
        config.controller_endpoint.clone(),
        tls.tls_config(),
        config.node_id,
    )
    .await?;
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    let deadline = Instant::now() + Duration::from_secs(300);
    let receipt = loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => return Ok(()),
            result = timeout_at(deadline, preparer.prepare_next()) => match result {
                Ok(Ok(Some(receipt))) if receipt.phase == ModuleReconciliationPhase::Prepared => break receipt,
                Ok(Ok(Some(_))) => return Err("owner rejected the first-install role preparation".into()),
                Ok(Ok(None)) => {}
                Ok(Err(error)) => tracing::warn!(%error, "waiting for the first-install owner assignment"),
                Err(_) => return Err("no first-install assignment before startup deadline".into()),
            }
        };
        tokio::select! {
            biased;
            _ = &mut shutdown => return Ok(()),
            _ = tokio::time::sleep(config.poll_interval) => {}
        }
    };

    let ingress = TcpListener::bind((Ipv4Addr::LOCALHOST, first.ingress_port)).await?;
    let mut core = tokio::select! {
        biased;
        _ = &mut shutdown => return Ok(()),
        result = observer.start_managed_first_install(receipt.rollout_id, &layout, first.child_port, &first.environment) => result?,
    };
    let healthy = tokio::select! {
        biased;
        _ = &mut shutdown => return core.drain().await.map_err(Into::into),
        result = core.report_healthy(&mut observer) => result?,
    };
    if !matches!(healthy, NativeServingHandoff::Recorded(_)) {
        core.drain().await?;
        return Err("managed Core never reached Healthy".into());
    }
    core.supervise_local_ingress(
        &mut observer,
        ingress,
        async { (&mut shutdown).await },
        async {
            let Some(drain_tls) = drain_tls else {
                return std::future::pending().await;
            };
            loop {
                match NativeDrainReporter::connect(
                    config.controller_endpoint.clone(), drain_tls.tls_config(), config.node_id,
                ).await {
                    Ok(reporter) => return reporter.wait_for_dispatch(receipt.rollout_id, config.poll_interval).await,
                    Err(error) => tracing::warn!(%error, "native drain supervisor could not connect; retaining ingress"),
                }
                tokio::time::sleep(config.poll_interval).await;
            }
        },
    )
    .await?
    .into_service_result()?;
    Ok(())
}
