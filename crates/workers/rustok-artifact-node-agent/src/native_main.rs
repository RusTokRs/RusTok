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
        report_preparation_pass(&mut preparer).await;
    }
    Ok(())
}

async fn report_preparation_pass(preparer: &mut NativeRolePreparer) {
    match preparer.prepare_next().await {
        Ok(Some(receipt)) if receipt.phase == ModuleReconciliationPhase::Failed => {
            tracing::warn!("owner recorded the native preparation failure");
        }
        Ok(Some(_)) => tracing::info!("owner recorded native role preparation"),
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "native preparation was not acknowledged"),
    }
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
        #[serde(default)]
        successor: Option<LocalSuccessorConfig>,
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
    let successor = match first.successor {
        Some(config) if first.maintenance_drain => {
            let key = std::env::var("RUSTOK_ARTIFACT_NODE_AGENT_LAUNCH_PUBLIC_KEY")?;
            config.validate(&key)?;
            Some((config, key))
        }
        Some(_) => {
            return Err("a successor handoff requires explicit maintenance drain opt-in".into());
        }
        None => None,
    };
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
    let mut terminal = core.supervise_local_ingress(
        &mut observer,
        ingress,
        async { (&mut shutdown).await },
        async {
            let Some(drain_tls) = drain_tls else {
                return std::future::pending().await;
            };
            // The retained child remains Active while the same node prepares
            // its next image. This connection only claims byte preparation;
            // a separate drain certificate and owner decision still gate stop.
            let preparation = async {
                loop {
                    report_preparation_pass(&mut preparer).await;
                    tokio::time::sleep(config.poll_interval).await;
                }
            };
            let stop = async {
                loop {
                    match NativeDrainReporter::connect(
                        config.controller_endpoint.clone(), drain_tls.tls_config(), config.node_id,
                    ).await {
                        Ok(reporter) => return reporter.wait_for_dispatch(receipt.rollout_id, config.poll_interval).await,
                        Err(error) => tracing::warn!(%error, "native drain supervisor could not connect; retaining ingress"),
                    }
                    tokio::time::sleep(config.poll_interval).await;
                }
            };
            tokio::pin!(preparation, stop);
            tokio::select! {
                biased;
                plan = &mut stop => plan,
                _ = &mut preparation => std::future::pending().await,
            }
        },
    )
    .await?;
    let stop = match terminal.planned_drain.take() {
        Some(rustok_artifact_node_agent::PlannedDrainOutcome::Recorded(receipt)) => Some(receipt),
        other => {
            // Do not erase an unacknowledged stop or release its fence.
            terminal.planned_drain = other;
            None
        }
    };
    terminal.into_service_result()?;
    if let (Some(stopped), Some((successor, key))) = (stop, successor) {
        run_paused_successor(
            &mut observer,
            &layout,
            &successor,
            &key,
            stopped,
            config.poll_interval,
            async { (&mut shutdown).await },
        )
        .await?;
    }
    Ok(())
}

#[cfg(any(target_os = "linux", windows))]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalSuccessorConfig {
    handoff_file: std::path::PathBuf,
    signed_evidence_file: std::path::PathBuf,
    operations_release_id: uuid::Uuid,
    loopback_port: u16,
    environment: std::collections::BTreeMap<String, String>,
}

#[cfg(any(target_os = "linux", windows))]
impl LocalSuccessorConfig {
    fn boot_config<'a>(
        &'a self,
        key: &'a str,
    ) -> rustok_artifact_node_agent::NativeSuccessorBootConfig<'a> {
        rustok_artifact_node_agent::NativeSuccessorBootConfig {
            signed_evidence_file: &self.signed_evidence_file,
            supervisor_public_key: key,
            operations_release_id: self.operations_release_id,
            runtime_environment: &self.environment,
            loopback_port: self.loopback_port,
        }
    }

    fn validate(&self, key: &str) -> Result<(), String> {
        if !self.handoff_file.is_absolute() || self.handoff_file == self.signed_evidence_file {
            return Err("successor handoff requires its own absolute delivery path".into());
        }
        self.boot_config(key).validate_settings()
    }
}

#[cfg(any(target_os = "linux", windows))]
async fn run_paused_successor(
    observer: &mut rustok_artifact_node_agent::NativeReadinessObserver,
    layout: &rustok_runtime::InstanceLayout,
    config: &LocalSuccessorConfig,
    key: &str,
    stopped: rustok_modules::ModuleStaticNativePredecessorDrainReceipt,
    poll_interval: std::time::Duration,
    shutdown: impl std::future::Future<Output = ()>,
) -> Result<(), String> {
    use std::time::Duration;
    use tokio::time::{Instant, sleep, timeout_at};

    tokio::pin!(shutdown);
    const HANDOFF_LIMIT: Duration = Duration::from_secs(300);
    const PAUSED_LIMIT: Duration = Duration::from_secs(300);
    let deadline = Instant::now() + HANDOFF_LIMIT;
    let handoff = tokio::select! {
        biased;
        _ = &mut shutdown => return Ok(()),
        result = timeout_at(deadline, async {
            loop {
                if let Some(handoff) = read_local_launch_handoff(&config.handoff_file).await? {
                    return Ok::<_, String>(handoff);
                }
                sleep(poll_interval).await;
            }
        }) => result.map_err(|_| "no signed successor handoff after the confirmed stop")??,
    };

    // Only transport retries are repeated, always with this same dispatch key.
    // After receiving a grant we try the boot once, never restart it here.
    let dispatch = uuid::Uuid::new_v4();
    let grant = tokio::select! {
        biased;
        _ = &mut shutdown => return Ok(()),
        result = timeout_at(deadline, async {
            loop {
                config.boot_config(key).validate_handoff(&stopped, &handoff)?;
                match observer.claim_successor_launch(&stopped, &handoff.signed_evidence_digest, dispatch).await {
                    Ok(Some(grant)) => return Ok::<_, String>(grant),
                    Ok(None) => {}
                    Err(error) => tracing::warn!(%error, "paused successor launch dispatch not acknowledged"),
                }
                sleep(poll_interval).await;
            }
        }) => result.map_err(|_| "no usable owner successor launch dispatch")??,
    };
    let boot = tokio::select! {
        biased;
        _ = &mut shutdown => return Ok(()),
        result = observer.start_managed_successor(grant, layout, config.boot_config(key)) => result?,
    };
    tracing::info!(rollout_id = %boot.receipt().rollout_id, pid = boot.receipt().process_id,
        "successor boot recorded; workers and traffic have not been admitted");
    boot.supervise_paused(shutdown, PAUSED_LIMIT).await
}

#[cfg(any(target_os = "linux", windows))]
async fn read_local_launch_handoff(
    path: &std::path::Path,
) -> Result<Option<rustok_runtime::NativeUpdateLaunchHandoff>, String> {
    use std::io::Read;
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        const MAX_BYTES: u64 = 8192;
        let invalid = || "successor delivery must be a bounded regular JSON file".to_string();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(invalid()),
        };
        if !path.is_absolute() || !meta.is_file() || meta.len() > MAX_BYTES {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|_| invalid())?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| invalid())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid());
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| invalid())
    })
    .await
    .map_err(|_| "successor handoff read did not complete".to_string())?
}
