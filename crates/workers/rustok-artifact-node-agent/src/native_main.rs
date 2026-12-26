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
            config.validate(&key, first.ingress_port)?;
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
pub(super) async fn run_local_recovery_boot() -> Result<(), Box<dyn std::error::Error + Send + Sync>>
{
    use rustok_artifact_node_agent::{NativeReadinessObserver, NativeSuccessorBootConfig};
    use rustok_modules::ModuleStaticNativePredecessorDrainReceipt;
    use rustok_runtime::NativeUpdateLaunchHandoff;
    use std::{collections::BTreeMap, path::PathBuf, time::Duration};
    use tokio::time::{Instant, timeout_at};

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Config {
        handoff_file: PathBuf,
        signed_evidence_file: PathBuf,
        stopped_receipt_file: PathBuf,
        boot_receipt_file: PathBuf,
        worker_handoff_file: Option<PathBuf>,
        readiness_file: Option<PathBuf>,
        traffic_handoff_file: Option<PathBuf>,
        ingress: Option<LocalRecoveryIngressConfig>,
        operations_release_id: uuid::Uuid,
        loopback_port: u16,
        environment: BTreeMap<String, String>,
    }
    init_tracing()?;
    if std::env::var("RUSTOK_INSTANCE_ROOT")?.trim().is_empty() {
        return Err("native Recovery boot requires its explicit prepared instance root".into());
    }
    let config_path = PathBuf::from(
        std::env::var_os("RUSTOK_ARTIFACT_NODE_AGENT_RECOVERY_BOOT_CONFIG")
            .ok_or("native Recovery boot config is required")?,
    );
    let config: Config = read_local_handoff(&config_path)
        .await?
        .ok_or("native Recovery boot config is missing")?;
    let paths = [
        &config.handoff_file,
        &config.signed_evidence_file,
        &config.stopped_receipt_file,
        &config.boot_receipt_file,
    ];
    if paths
        .iter()
        .enumerate()
        .any(|(i, path)| !path.is_absolute() || paths[..i].contains(path))
        || config
            .boot_receipt_file
            .parent()
            .is_none_or(|path| !path.is_dir())
        || !matches!(std::fs::symlink_metadata(&config.boot_receipt_file), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    {
        return Err(
            "native Recovery boot needs separate absolute input paths and a fresh receipt path"
                .into(),
        );
    }

    let workers = match (&config.worker_handoff_file, &config.readiness_file) {
        (None, None) => None,
        (Some(delivery), Some(readiness))
            if delivery != readiness
                && [delivery, readiness].into_iter().all(|path| {
                    path.is_absolute()
                        && !paths.contains(&path)
                        && path.parent().is_some_and(std::path::Path::is_dir)
                        && matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
                }) => Some((delivery, readiness)),
        _ => return Err("Recovery workers need distinct fresh absolute handoff and readiness paths".into()),
    };

    if let Some(traffic) = &config.traffic_handoff_file
        && !workers.is_some_and(|(delivery, readiness)| {
            traffic.is_absolute() && traffic != delivery && traffic != readiness
                && !paths.contains(&traffic)
                && traffic.parent().is_some_and(std::path::Path::is_dir)
                && matches!(std::fs::symlink_metadata(traffic), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        })
    {
        return Err("Recovery traffic requires its own fresh absolute handoff path and configured workers".into());
    }

    if let Some(ingress) = &config.ingress {
        let traffic = config
            .traffic_handoff_file
            .as_ref()
            .ok_or("Recovery ingress needs local traffic")?;
        let (delivery, readiness) = workers.ok_or("Recovery ingress needs workers")?;
        let mut used = paths.to_vec();
        used.extend([traffic, delivery, readiness]);
        if [0, config.loopback_port].contains(&ingress.port) {
            return Err("Recovery ingress needs a distinct nonzero loopback port".into());
        }
        for path in [
            &ingress.request_file,
            &ingress.handoff_file,
            &ingress.receipt_file,
        ]
        .into_iter()
        .chain(ingress.serving_handoff_file.iter())
        {
            if !path.is_absolute()
                || used.contains(&path)
                || path.parent().is_none_or(|parent| !parent.is_dir())
                || !matches!(std::fs::symlink_metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
            {
                return Err(
                    "Recovery ingress requires separate fresh absolute exchange paths".into(),
                );
            }
            used.push(path);
        }
    }

    let stopped: ModuleStaticNativePredecessorDrainReceipt =
        read_local_handoff(&config.stopped_receipt_file)
            .await?
            .ok_or("confirmed Recovery exit receipt is missing")?;
    let handoff: NativeUpdateLaunchHandoff = read_local_handoff(&config.handoff_file)
        .await?
        .ok_or("signed Recovery launch handoff is missing")?;
    let settings = NativeRolePreparerConfig::from_environment()?;
    let tls = MutualTlsClientConfig::from_env_prefix(CONTROLLER_TLS_PREFIX)?;
    let layout = resolve_instance_layout_from_environment()?;
    let key = std::env::var("RUSTOK_ARTIFACT_NODE_AGENT_RECOVERY_LAUNCH_PUBLIC_KEY")?;
    let boot_config = NativeSuccessorBootConfig {
        signed_evidence_file: &config.signed_evidence_file,
        supervisor_public_key: &key,
        operations_release_id: config.operations_release_id,
        runtime_environment: &config.environment,
        loopback_port: config.loopback_port,
    };
    boot_config.validate_handoff(&stopped, &handoff)?;
    let remaining = handoff
        .expires_unix_ms
        .checked_sub(chrono::Utc::now().timestamp_millis())
        .and_then(|ms| ms.checked_sub(500))
        .and_then(|ms| u64::try_from(ms).ok())
        .filter(|ms| (1..=300_000).contains(ms))
        .ok_or("Recovery launch handoff has no bounded time left")?;
    let deadline = Instant::now() + Duration::from_millis(remaining);
    let mut observer = NativeReadinessObserver::connect(
        settings.controller_endpoint,
        tls.tls_config(),
        settings.node_id,
    )
    .await?;
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    let dispatch_key = uuid::Uuid::new_v4();
    let grant = tokio::select! {
        biased;
        _ = &mut shutdown => return Ok(()),
        result = timeout_at(Instant::now() + Duration::from_secs(10),
            observer.claim_recovery_launch(&stopped, &handoff.signed_evidence_digest, dispatch_key)) => {
            result.map_err(|_| "native Recovery launch claim timed out")??
                .ok_or("no current signed Recovery launch dispatch for this executor")?
        }
    };
    let boot = observer
        .start_managed_successor(grant, &layout, boot_config, deadline)
        .await?;
    if let Err(error) = publish_local_record(&config.boot_receipt_file, boot.receipt()).await {
        boot.drain().await?;
        return Err(error.into());
    }
    if let Some((delivery, readiness)) = workers {
        let ingress = config.ingress.as_ref().map(|ingress| {
            rustok_artifact_node_agent::NativeRecoveryIngress {
                observer: &mut observer,
                port: ingress.port,
                exchange: ingress,
            }
        });
        boot.supervise_recovery_workers(
            async {
                loop {
                    if let Some(handoff) = read_local_handoff(delivery).await? {
                        return Ok(handoff);
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            |observation| publish_local_record(readiness, observation),
            async {
                let Some(path) = &config.traffic_handoff_file else {
                    return Ok(None);
                };
                loop {
                    if let Some(handoff) = read_local_handoff(path).await? {
                        return Ok(Some(handoff));
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            },
            ingress,
            shutdown,
            deadline,
        )
        .await?;
    } else {
        boot.supervise_paused(shutdown, deadline.saturating_duration_since(Instant::now()))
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
    #[serde(default)]
    worker_handoff_file: Option<std::path::PathBuf>,
    #[serde(default)]
    traffic: Option<LocalTrafficConfig>,
    #[serde(default)]
    ingress: Option<LocalIngressConfig>,
    operations_release_id: uuid::Uuid,
    loopback_port: u16,
    environment: std::collections::BTreeMap<String, String>,
}

#[cfg(any(target_os = "linux", windows))]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalTrafficConfig {
    observation_file: std::path::PathBuf,
    handoff_file: std::path::PathBuf,
}

#[cfg(any(target_os = "linux", windows))]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalRecoveryIngressConfig {
    port: u16,
    request_file: std::path::PathBuf,
    handoff_file: std::path::PathBuf,
    receipt_file: std::path::PathBuf,
    #[serde(default)]
    serving_handoff_file: Option<std::path::PathBuf>,
}

#[cfg(any(target_os = "linux", windows))]
async fn exchange_ingress_handoff(
    request_path: &std::path::Path,
    handoff_path: &std::path::Path,
    request: rustok_modules::ModuleStaticNativeIngressRequest,
) -> Result<rustok_modules::ModuleStaticNativeIngressHandoff, String> {
    publish_local_record(request_path, request).await?;
    loop {
        if let Some(handoff) = read_local_handoff(handoff_path).await? {
            return Ok(handoff);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[cfg(any(target_os = "linux", windows))]
#[async_trait::async_trait]
impl rustok_artifact_node_agent::NativeIngressExchange for LocalRecoveryIngressConfig {
    async fn await_publication(
        &self,
        request: rustok_modules::ModuleStaticNativeIngressRequest,
    ) -> Result<rustok_modules::ModuleStaticNativeIngressHandoff, String> {
        exchange_ingress_handoff(&self.request_file, &self.handoff_file, request).await
    }

    async fn record_receipt(
        &self,
        receipt: rustok_modules::ModuleStaticNativeIngressObservationReceipt,
    ) -> Result<(), String> {
        publish_local_record(&self.receipt_file, receipt).await
    }

    async fn await_serving(
        &self,
    ) -> Result<rustok_modules::ModuleStaticNativeServingHandoff, String> {
        await_local_serving_handoff(self.serving_handoff_file.as_deref()).await
    }
}

#[cfg(any(target_os = "linux", windows))]
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalIngressConfig {
    port: u16,
    request_file: std::path::PathBuf,
    handoff_file: std::path::PathBuf,
    receipt_file: std::path::PathBuf,
    #[serde(default)]
    serving_handoff_file: Option<std::path::PathBuf>,
    #[serde(default)]
    recovery_exit_file: Option<std::path::PathBuf>,
}

#[cfg(any(target_os = "linux", windows))]
#[async_trait::async_trait]
impl rustok_artifact_node_agent::NativeIngressExchange for LocalIngressConfig {
    async fn await_publication(
        &self,
        request: rustok_modules::ModuleStaticNativeIngressRequest,
    ) -> Result<rustok_modules::ModuleStaticNativeIngressHandoff, String> {
        exchange_ingress_handoff(&self.request_file, &self.handoff_file, request).await
    }

    async fn record_receipt(
        &self,
        receipt: rustok_modules::ModuleStaticNativeIngressObservationReceipt,
    ) -> Result<(), String> {
        publish_local_record(&self.receipt_file, receipt).await
    }

    fn recovery_stop_enabled(&self) -> bool {
        self.recovery_exit_file.is_some()
    }

    async fn record_recovery_exit(
        &self,
        exit: rustok_artifact_node_agent::NativeRecoveryExit,
    ) -> Result<(), String> {
        let path = self
            .recovery_exit_file
            .as_deref()
            .ok_or("no local Recovery exit path")?;
        publish_local_record(path, exit).await
    }

    async fn await_serving(
        &self,
    ) -> Result<rustok_modules::ModuleStaticNativeServingHandoff, String> {
        await_local_serving_handoff(self.serving_handoff_file.as_deref()).await
    }
}

#[cfg(any(target_os = "linux", windows))]
async fn await_local_serving_handoff(
    path: Option<&std::path::Path>,
) -> Result<rustok_modules::ModuleStaticNativeServingHandoff, String> {
    let Some(path) = path else {
        return std::future::pending().await;
    };
    loop {
        if let Some(handoff) = read_local_handoff(path).await? {
            return Ok(handoff);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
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

    fn validate(&self, key: &str, previous_ingress_port: u16) -> Result<(), String> {
        if self.loopback_port == previous_ingress_port {
            return Err(
                "successor private listener must not reuse the incumbent ingress port".into(),
            );
        }
        if !self.handoff_file.is_absolute() || self.handoff_file == self.signed_evidence_file {
            return Err("successor handoff requires its own absolute delivery path".into());
        }
        if self.worker_handoff_file.as_ref().is_some_and(|path| {
            !path.is_absolute() || path == &self.handoff_file || path == &self.signed_evidence_file
        }) {
            return Err("worker handoff requires a separate absolute delivery path".into());
        }
        if self.ingress.is_some() && self.traffic.is_none() {
            return Err("ingress requires a separate loopback traffic approval".into());
        }
        if let Some(traffic) = &self.traffic {
            let worker = self
                .worker_handoff_file
                .as_ref()
                .ok_or("traffic requires a separate configured worker handoff")?;
            let mut paths = vec![
                &self.handoff_file,
                &self.signed_evidence_file,
                worker,
                &traffic.observation_file,
                &traffic.handoff_file,
            ];
            if let Some(ingress) = &self.ingress {
                if [0, previous_ingress_port, self.loopback_port].contains(&ingress.port) {
                    return Err("successor ingress needs a distinct nonzero loopback port".into());
                }
                paths.extend([
                    &ingress.request_file,
                    &ingress.handoff_file,
                    &ingress.receipt_file,
                ]);
                paths.extend(ingress.serving_handoff_file.iter());
                if let Some(exit) = &ingress.recovery_exit_file {
                    if ingress.serving_handoff_file.is_none()
                        || !exit.is_absolute()
                        || exit.parent().is_none_or(|parent| !parent.is_dir())
                        || !matches!(
                            std::fs::symlink_metadata(exit),
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound
                        )
                    {
                        return Err(
                            "Recovery stop requires renewable serving and a fresh exit path".into(),
                        );
                    }
                    paths.push(exit);
                }
            }
            if paths
                .iter()
                .enumerate()
                .any(|(i, path)| !path.is_absolute() || paths[..i].contains(path))
            {
                return Err(
                    "successor traffic and ingress require separate absolute exchange paths".into(),
                );
            }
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
                if let Some(handoff) = read_local_handoff::<rustok_runtime::NativeUpdateLaunchHandoff>(&config.handoff_file).await? {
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
        result = observer.start_managed_successor(grant, layout, config.boot_config(key), Instant::now() + PAUSED_LIMIT) => result?,
    };
    tracing::info!(rollout_id = %boot.receipt().rollout_id, pid = boot.receipt().process_id,
        "successor boot recorded; workers and traffic have not been admitted");
    let Some(path) = &config.worker_handoff_file else {
        return boot.supervise_paused(shutdown, PAUSED_LIMIT).await;
    };
    let ingress =
        config.ingress.as_ref().map(
            |ingress| rustok_artifact_node_agent::NativeSuccessorIngress {
                observer,
                port: ingress.port,
                exchange: ingress,
            },
        );
    boot.supervise_worker_traffic_with_ingress(
        async {
            loop {
                if let Some(handoff) = read_local_handoff(path).await? {
                    return Ok(handoff);
                }
                sleep(poll_interval).await;
            }
        },
        |observation| async move {
            let Some(traffic) = &config.traffic else {
                return Ok(None);
            };
            publish_local_record(&traffic.observation_file, observation).await?;
            loop {
                if let Some(handoff) = read_local_handoff(&traffic.handoff_file).await? {
                    return Ok(Some(handoff));
                }
                sleep(poll_interval.min(Duration::from_millis(100))).await;
            }
        },
        ingress,
        shutdown,
        PAUSED_LIMIT,
    )
    .await
}

#[cfg(any(target_os = "linux", windows))]
async fn publish_local_record(
    path: &std::path::Path,
    record: impl serde::Serialize,
) -> Result<(), String> {
    use std::io::Write;
    let path = path.to_owned();
    let bytes = serde_json::to_vec(&record).map_err(|_| "cannot encode the local update record")?;
    tokio::task::spawn_blocking(move || {
        let parent = path
            .parent()
            .filter(|_| path.is_absolute())
            .ok_or("update record needs a provisioned absolute path")?;
        let temp = parent.join(format!(".update-record-{}", uuid::Uuid::new_v4()));
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)
            .map_err(|_| "cannot open the local update record staging file")?;
        let result = file.write_all(&bytes).and_then(|()| file.sync_all());
        drop(file);
        // Same-directory hard link gives atomic create-without-replace
        // on Linux and Windows; an obsolete destination is never overwritten.
        let published = result.and_then(|()| std::fs::hard_link(&temp, &path));
        let removed = std::fs::remove_file(&temp);
        published.map_err(|_| "cannot publish the one-use update record")?;
        removed.map_err(|_| "cannot clear the update record staging file")
    })
    .await
    .map_err(|_| "update record publication did not complete")?
    .map_err(str::to_owned)
}

#[cfg(any(target_os = "linux", windows))]
async fn read_local_handoff<T: serde::de::DeserializeOwned + Send + 'static>(
    path: &std::path::Path,
) -> Result<Option<T>, String> {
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

#[cfg(all(test, any(target_os = "linux", windows)))]
mod tests {
    use super::*;
    use rustok_modules::{
        ModuleStaticNativeLaunchBootReceipt, ModuleStaticNativeReadinessObservation,
        ModuleStaticNativeReadinessStatus,
    };
    use uuid::Uuid;

    /// Child of the disposable PostgreSQL stock launch fixture. It supplies
    /// its fixture-owned drain receipt to the production supervisor instead
    /// of supervising a real predecessor. No production entry point exists.
    #[tokio::test]
    #[ignore = "child process of the disposable PostgreSQL stock launch fixture"]
    async fn stock_paused_successor_subprocess() {
        use std::{path::PathBuf, time::Duration};
        let path = PathBuf::from(std::env::var_os("RUSTOK_STOCK_AGENT_TEST_CONFIG").unwrap());
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fixture {
            successor: LocalSuccessorConfig,
            stopped: rustok_modules::ModuleStaticNativePredecessorDrainReceipt,
            shutdown: PathBuf,
        }
        let fixture: Fixture = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let config = NativeRolePreparerConfig::from_environment().unwrap();
        let layout = resolve_instance_layout_from_environment().unwrap();
        let tls = MutualTlsClientConfig::from_env_prefix(CONTROLLER_TLS_PREFIX).unwrap();
        let mut observer = rustok_artifact_node_agent::NativeReadinessObserver::connect(
            config.controller_endpoint,
            tls.tls_config(),
            config.node_id,
        )
        .await
        .unwrap();
        let key = std::env::var("RUSTOK_ARTIFACT_NODE_AGENT_LAUNCH_PUBLIC_KEY").unwrap();
        fixture.successor.validate(&key, 0).unwrap();
        run_paused_successor(
            &mut observer,
            &layout,
            &fixture.successor,
            &key,
            fixture.stopped,
            Duration::from_millis(100),
            async {
                while !fixture.shutdown.is_file() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    #[ignore = "child of the disposable PostgreSQL maintenance fixture"]
    async fn stock_predecessor_drain_subprocess() {
        use std::{collections::BTreeMap, path::PathBuf, process::Stdio, time::Duration};

        use rustok_artifact_node_agent::{ManagedNativeDrain, NativeDrainReporter};
        use rustok_runtime::{RoleMaterializationRequest, snapshot_native_role_for_probe};

        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fixture {
            role: RoleMaterializationRequest,
            port: u16,
            ready: PathBuf,
            receipt: PathBuf,
            shutdown: PathBuf,
            environment: BTreeMap<String, String>,
        }
        let path = std::env::var_os("RUSTOK_STOCK_AGENT_TEST_CONFIG").unwrap();
        let fixture: Fixture = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let config = NativeRolePreparerConfig::from_environment().unwrap();
        let layout = resolve_instance_layout_from_environment().unwrap();
        let tls =
            MutualTlsClientConfig::from_env_prefix("RUSTOK_ARTIFACT_NODE_AGENT_DRAIN_CONTROLLER")
                .unwrap();
        let reporter = NativeDrainReporter::connect(
            config.controller_endpoint,
            tls.tls_config(),
            config.node_id,
        )
        .await
        .unwrap();
        let snap = snapshot_native_role_for_probe(&layout, &fixture.role).unwrap();
        let log = std::fs::File::create(fixture.receipt.with_extension("log")).unwrap();
        // The predecessor's release and Active lease are fixture-owned.
        // This is a real Digital Case process, run in ordinary managed mode.
        let mut command = tokio::process::Command::new(snap.executable());
        #[cfg(target_os = "linux")]
        command.process_group(0);
        let mut child = command
            .arg("native-managed")
            .current_dir(snap.working_directory())
            .env_clear()
            .envs(fixture.environment)
            .env("RUSTOK_INSTANCE_ROOT", layout.root())
            .env("RUSTOK_BINDING", "127.0.0.1")
            .env("RUSTOK_PORT", fixture.port.to_string())
            .env("DATABASE_AUTO_MIGRATE", "false")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::from(log))
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let mut drain = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if tokio::net::TcpStream::connect(("127.0.0.1", fixture.port))
                    .await
                    .is_ok()
                {
                    break;
                }
                assert!(
                    child.try_wait().unwrap().is_none(),
                    "predecessor exited before binding"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            ManagedNativeDrain::track(&snap, &mut child, fixture.port)
                .await
                .unwrap()
        })
        .await
        .unwrap();
        publish_local_record(&fixture.ready, pid).await.unwrap();
        let intent = tokio::select! {
            result = tokio::time::timeout(
                Duration::from_secs(45),
                reporter.wait_for_dispatch(fixture.role.operation_id, Duration::from_millis(100)),
            ) => Some(result.unwrap()),
            _ = async {
                while !fixture.shutdown.is_file() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            } => None,
        };
        let Some(mut plan) = intent else {
            drain.drain(Duration::from_secs(10)).await.unwrap();
            return;
        };
        let exit = drain.drain(Duration::from_secs(10)).await.unwrap();
        assert_eq!(exit.pid(), pid);
        let receipt = plan.record_exit(&exit).await.unwrap();
        publish_local_record(&fixture.receipt, receipt)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn traffic_observation_publication_is_atomic_and_refuses_to_replace() {
        struct Scratch(std::path::PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                if let Err(error) = std::fs::remove_dir_all(&self.0) {
                    tracing::warn!(%error, "could not remove readiness test directory");
                }
            }
        }
        let root =
            Scratch(std::env::temp_dir().join(format!("rustok-traffic-file-{}", Uuid::new_v4())));
        std::fs::create_dir(&root.0).unwrap();
        let observation_file = root.0.join("observation.json");
        let digest = |c: &str| format!("sha256:{}", c.repeat(64));
        let sample = ModuleStaticNativeReadinessObservation {
            boot: ModuleStaticNativeLaunchBootReceipt {
                rollout_id: Uuid::new_v4(),
                node_id: Uuid::new_v4().to_string(),
                dispatch_key: Uuid::new_v4(),
                signed_evidence_digest: digest("a"),
                artifact_digest: digest("b"),
                process_id: 71,
            },
            worker_admission_key: Uuid::new_v4(),
            loopback_port: 5100,
            checked_at: chrono::Utc::now(),
            status: ModuleStaticNativeReadinessStatus::Ok,
            response_digest: digest("c"),
        };
        publish_local_record(&observation_file, sample.clone())
            .await
            .unwrap();
        let changed = ModuleStaticNativeReadinessObservation {
            status: ModuleStaticNativeReadinessStatus::Degraded,
            ..sample.clone()
        };
        assert!(
            publish_local_record(&observation_file, changed)
                .await
                .is_err()
        );
        assert_eq!(
            read_local_handoff(&observation_file).await.unwrap(),
            Some(sample)
        );
        assert_eq!(std::fs::read_dir(&root.0).unwrap().count(), 1);

        let config = LocalSuccessorConfig {
            handoff_file: root.0.join("launch-handoff.json"),
            signed_evidence_file: root.0.join("launch-proof.json"),
            worker_handoff_file: Some(root.0.join("worker-handoff.json")),
            traffic: Some(LocalTrafficConfig {
                observation_file,
                handoff_file: root.0.join("traffic-handoff.json"),
            }),
            ingress: None,
            operations_release_id: Uuid::new_v4(),
            loopback_port: 5100,
            environment: std::collections::BTreeMap::new(),
        };
        assert_eq!(
            config.validate("unused", 5100).unwrap_err(),
            "successor private listener must not reuse the incumbent ingress port"
        );
    }
}
