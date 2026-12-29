//! # rustok-installer-cli
//!
//! Selected `rustok-cli` command provider for installer operator commands.
//! It owns terminal-adapter mapping only and delegates plan, preflight, and
//! seed semantics to `rustok-installer`.

use std::{io::Read, path::Path, time::Duration};

use rustok_artifact_node_transport::GrpcInstallerController;
use rustok_cli_core::{
    CliCoreError, CliCoreResult, CommandDescriptor, CommandOutcome, CommandProvider, CommandRequest,
};
use rustok_events_module::runtime_publisher;
use rustok_installer::{
    AdminBootstrap, DEFAULT_INSTALL_LOCK_TTL_SECS, DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE,
    DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE, DatabaseConfig, DatabaseEngine,
    InstallApplyOptions, InstallDemoOutcome, InstallDemoPort, InstallDeploymentPort,
    InstallEnvironment, InstallEventDelivery, InstallExecutionError, InstallPlan, InstallProfile,
    InstallTopology, InstallTopologyMode, InstallVerificationOutcome, MAX_INSTALL_LOCK_TTL_SECS,
    ModuleSelection, SecretMode, SecretRef, SecretValue, SeedExecutionRequest, SeedProfile,
    SeedTenantRequest, SeedUserRequest, TenantBootstrap, bind_instance_placement,
    build_install_lock_owner, execute_install_apply, execute_seed_profile,
    is_valid_install_lock_ttl_secs, load_base_distribution_receipt, redact_install_plan,
};
use rustok_installer_persistence::{
    CoreInstallPreparation, CoreInstallTarget, CoreRecoveryCutover, CoreRecoveryDrainTarget,
    CoreRecoveryServing, CoreUpdateActivation, CoreUpdateHost, CoreUpdateIngress,
    CoreUpdateMaintenance, CoreUpdatePreparation, CoreUpdateRollbackRehearsal, CoreUpdateServing,
    CoreUpdateTraffic, CoreUpdateTrafficHost, CoreUpdateWorkers, InstallerDeployment,
    InstallerOperationsTools, InstallerPersistenceService, InstallerStaticModuleSettings,
    PreparedCoreFiles, SeaOrmInstallerApplyPorts, SeaOrmInstallerBootstrapPorts,
    SeaOrmInstallerPorts, authorize_core_recovery_launch_file, authorize_core_update_launch_file,
    inspect_core_recovery_activation, inspect_core_recovery_cutover, inspect_core_recovery_ingress,
    inspect_core_update_activation, inspect_core_update_ingress, inspect_core_update_serving,
};
use rustok_runtime::{RuntimeComposition, db_clone};
use rustok_worker_transport::MutualTlsClientConfig;
use uuid::Uuid;

mod backup_target;

pub struct InstallerCommandProvider {
    runtime: RuntimeComposition,
    deployment: InstallerDeployment,
}

impl InstallerCommandProvider {
    pub fn new(runtime: RuntimeComposition) -> Self {
        let deployment = runtime
            .host()
            .and_then(|host| host.shared_get::<InstallerDeployment>())
            .unwrap_or_default();
        Self {
            runtime,
            deployment,
        }
    }

    /// Binds trusted local deployment tools during fresh bootstrap, before a
    /// runtime database exists. Command input cannot select this provider.
    pub fn with_deployment(mut self, deployment: InstallerDeployment) -> Self {
        self.deployment = deployment;
        self
    }

    fn selected_deployment(&self) -> CliCoreResult<InstallerDeployment> {
        if self.deployment.supports_distribution_deployment() {
            return Ok(self.deployment.clone());
        }
        let Some(path) = std::env::var_os("RUSTOK_INSTALL_PREPARED_CORE_CONFIG") else {
            return Ok(InstallerDeployment::default());
        };
        let config = load_prepared_core_config(Path::new(&path))?;
        let tls =
            MutualTlsClientConfig::from_env_prefix("RUSTOK_INSTALL_CONTROLLER").map_err(failed)?;
        let controller =
            GrpcInstallerController::new(config.controller_endpoint, &tls).map_err(failed)?;
        InstallerDeployment::prepared_core(
            config.preparation,
            &config.supervisor_public_key,
            config.files,
            config.tools,
            controller,
            Duration::from_secs(config.rollout_timeout_secs),
        )
        .map_err(failed)
    }

    pub fn runtime(&self) -> &RuntimeComposition {
        &self.runtime
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PreparedCoreConfig {
    controller_endpoint: String,
    supervisor_public_key: String,
    preparation: CoreInstallPreparation,
    tools: InstallerOperationsTools,
    files: PreparedCoreFiles,
    rollout_timeout_secs: u64,
}

fn load_prepared_core_config(path: &Path) -> CliCoreResult<PreparedCoreConfig> {
    load_provisioned_json(path, "RUSTOK_INSTALL_PREPARED_CORE_CONFIG")
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PreparedCoreUpdateConfig {
    controller_endpoint: String,
    preparation: CoreUpdatePreparation,
    tools: InstallerOperationsTools,
    recovery_backup: std::path::PathBuf,
}

fn load_provisioned_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    name: &str,
) -> CliCoreResult<T> {
    const MAX_CONFIG_BYTES: u64 = 128 * 1024;
    let invalid = || {
        failed(format!(
            "{name} must be a bounded absolute regular JSON file"
        ))
    };
    if !path.is_absolute() {
        return Err(invalid());
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|_| invalid())?;
    if !metadata.is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return Err(invalid());
    }
    let file = std::fs::File::open(path).map_err(|_| invalid())?;
    if !file.metadata().map_err(|_| invalid())?.is_file() {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(invalid());
    }
    serde_json::from_slice(&bytes).map_err(|_| invalid())
}

fn update_target_options(
    args: &serde_json::Value,
    inspect: bool,
) -> CliCoreResult<(String, SecretRef)> {
    let options = &args["options"];
    let root = option(options, "root").ok_or_else(|| input("native update requires --root"))?;
    if !Path::new(&root).is_absolute() {
        return Err(input("native update requires an absolute --root"));
    }
    if options.as_object().is_some_and(|fields| {
        fields.keys().any(|name| {
            !matches!(name.as_str(), "root" | "database_secret_ref")
                && !(inspect && name == "rollout_id")
        })
    }) {
        return Err(input("unsupported native update option"));
    }
    let reference = option(options, "database_secret_ref")
        .ok_or_else(|| input("native update requires --database-secret-ref"))?;
    Ok((root, SecretRef::parse_cli_value(&reference).map_err(input)?))
}

fn update_database_url(reference: SecretRef) -> CliCoreResult<String> {
    rustok_installer::resolve_local_secret_value(
        &SecretValue::Reference { reference },
        "native update database URL",
    )
    .map_err(failed)
}

fn update_controller(endpoint: String) -> CliCoreResult<GrpcInstallerController> {
    let tls =
        MutualTlsClientConfig::from_env_prefix("RUSTOK_INSTALL_CONTROLLER").map_err(failed)?;
    GrpcInstallerController::new(endpoint, &tls).map_err(failed)
}

enum UpdatePreparationCommand {
    Stage,
    DrainPlan,
    LaunchPlan,
    WorkerPlan,
}

async fn install_update_preparation_command(
    args: &serde_json::Value,
    command: UpdatePreparationCommand,
) -> CliCoreResult<CommandOutcome> {
    let inspect = !matches!(command, UpdatePreparationCommand::Stage);
    let (root, database_ref) = update_target_options(args, inspect)?;
    let rollout = if inspect {
        Some(
            option(&args["options"], "rollout_id")
                .and_then(|value| Uuid::parse_str(&value).ok())
                .filter(|id| !id.is_nil())
                .ok_or_else(|| {
                    input("native update plan inspection requires a valid --rollout-id")
                })?,
        )
    } else {
        None
    };
    let path = std::env::var_os("RUSTOK_INSTALL_PREPARED_UPDATE_CONFIG").ok_or_else(|| {
        failed("no independently provisioned RUSTOK_INSTALL_PREPARED_UPDATE_CONFIG")
    })?;
    let config: PreparedCoreUpdateConfig =
        load_provisioned_json(Path::new(&path), "RUSTOK_INSTALL_PREPARED_UPDATE_CONFIG")?;
    let supervisor_public_key = std::env::var("RUSTOK_INSTALL_UPDATE_SUPERVISOR_PUBLIC_KEY")
        .map_err(|_| {
            failed("no independently provisioned RUSTOK_INSTALL_UPDATE_SUPERVISOR_PUBLIC_KEY")
        })?;
    let database_url = update_database_url(database_ref)?;
    let host = CoreUpdateHost {
        supervisor_public_key: &supervisor_public_key,
        instance_root: Path::new(&root),
        recovery_file: config.recovery_backup,
        tools: config.tools,
        controller: update_controller(config.controller_endpoint)?,
    };
    if let Some(rollout_id) = rollout {
        return match command {
            UpdatePreparationCommand::DrainPlan => {
                let plan = config
                    .preparation
                    .inspect_drain_plan(host, &database_url, rollout_id)
                    .await
                    .map_err(failed)?;
                Ok(
                    CommandOutcome::success("Native drain plan inspected; no stop authorized")
                        .with_data(serde_json::to_value(plan).map_err(failed)?),
                )
            }
            UpdatePreparationCommand::LaunchPlan => {
                let plan = config
                    .preparation
                    .inspect_launch_plan(host, &database_url, rollout_id)
                    .await
                    .map_err(failed)?;
                Ok(
                    CommandOutcome::success("Native launch plan inspected; no start authorized")
                        .with_data(serde_json::to_value(plan).map_err(failed)?),
                )
            }
            UpdatePreparationCommand::WorkerPlan => {
                let plan = config
                    .preparation
                    .inspect_worker_plan(host, &database_url, rollout_id)
                    .await
                    .map_err(failed)?;
                Ok(CommandOutcome::success("")
                    .with_data(serde_json::to_value(plan).map_err(failed)?))
            }
            UpdatePreparationCommand::Stage => Err(input("staging does not accept a rollout ID")),
        };
    }
    let receipt = config
        .preparation
        .stage(host, &database_url)
        .await
        .map_err(failed)?;
    Ok(
        CommandOutcome::success("Native update queued for preparation only")
            .with_data(serde_json::to_value(receipt).map_err(failed)?),
    )
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreUpdateMaintenanceConfig {
    controller_endpoint: String,
    maintenance: CoreUpdateMaintenance,
    rollback_rehearsal: CoreUpdateRollbackRehearsal,
    tools: InstallerOperationsTools,
    recovery_backup: std::path::PathBuf,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreRecoveryDrainConfig {
    controller_endpoint: String,
    inspection: CoreRecoveryDrainTarget,
    tools: InstallerOperationsTools,
    recovery_backup: std::path::PathBuf,
}

enum RecoveryPlanCommand {
    Drain,
    Launch,
    Workers,
}

async fn install_recovery_plan_command(
    args: &serde_json::Value,
    kind: RecoveryPlanCommand,
) -> CliCoreResult<CommandOutcome> {
    let (root, database_ref) = update_target_options(args, true)?;
    let rollout_id = option(&args["options"], "rollout_id")
        .and_then(|value| Uuid::parse_str(&value).ok())
        .filter(|id| !id.is_nil())
        .ok_or_else(|| input("native recovery plan inspection requires a valid --rollout-id"))?;
    const CONFIG: &str = "RUSTOK_INSTALL_RECOVERY_DRAIN_CONFIG";
    let path = std::env::var_os(CONFIG)
        .ok_or_else(|| failed(format!("no independently provisioned {CONFIG}")))?;
    let config: CoreRecoveryDrainConfig = load_provisioned_json(Path::new(&path), CONFIG)?;
    let database_url = update_database_url(database_ref)?;
    let host = CoreUpdateHost {
        supervisor_public_key: "", // Read-only inspection carries no operator grant.
        instance_root: Path::new(&root),
        recovery_file: config.recovery_backup,
        tools: config.tools,
        controller: update_controller(config.controller_endpoint)?,
    };
    let plan = match kind {
        RecoveryPlanCommand::Launch => serde_json::to_value(
            config
                .inspection
                .inspect_launch(host, &database_url, rollout_id)
                .await
                .map_err(failed)?,
        ),
        RecoveryPlanCommand::Drain => serde_json::to_value(
            config
                .inspection
                .inspect(host, &database_url, rollout_id)
                .await
                .map_err(failed)?,
        ),
        RecoveryPlanCommand::Workers => serde_json::to_value(
            config
                .inspection
                .inspect_worker_plan(host, &database_url, rollout_id)
                .await
                .map_err(failed)?,
        ),
    }
    .map_err(failed)?;
    Ok(CommandOutcome::success("").with_data(plan))
}

async fn install_update_maintenance_command(
    args: &serde_json::Value,
    recovery: bool,
) -> CliCoreResult<CommandOutcome> {
    let (root, database_ref) = update_target_options(args, false)?;
    let (config_key, supervisor_key, rehearsal_key) = if recovery {
        (
            "RUSTOK_INSTALL_RECOVERY_MAINTENANCE_CONFIG",
            "RUSTOK_INSTALL_RECOVERY_SUPERVISOR_PUBLIC_KEY",
            "RUSTOK_INSTALL_RECOVERY_REHEARSAL_PUBLIC_KEY",
        )
    } else {
        (
            "RUSTOK_INSTALL_UPDATE_MAINTENANCE_CONFIG",
            "RUSTOK_INSTALL_MAINTENANCE_SUPERVISOR_PUBLIC_KEY",
            "RUSTOK_INSTALL_ROLLBACK_REHEARSAL_PUBLIC_KEY",
        )
    };
    let path = std::env::var_os(config_key)
        .ok_or_else(|| failed(format!("no independently provisioned {config_key}")))?;
    let config: CoreUpdateMaintenanceConfig = load_provisioned_json(Path::new(&path), config_key)?;
    let supervisor_public_key = std::env::var(supervisor_key)
        .map_err(|_| failed(format!("no independently provisioned {supervisor_key}")))?;
    let rehearsal_public_key = std::env::var(rehearsal_key)
        .map_err(|_| failed(format!("no independently provisioned {rehearsal_key}")))?;
    let database_url = update_database_url(database_ref)?;
    let host = CoreUpdateHost {
        supervisor_public_key: &supervisor_public_key,
        instance_root: Path::new(&root),
        recovery_file: config.recovery_backup,
        tools: config.tools,
        controller: update_controller(config.controller_endpoint)?,
    };
    let (message, receipt) = if recovery {
        (
            "",
            config
                .maintenance
                .authorize_recovery(
                    host,
                    &database_url,
                    &config.rollback_rehearsal,
                    &rehearsal_public_key,
                )
                .await,
        )
    } else {
        (
            "Native maintenance authorized; process stop not yet observed",
            config
                .maintenance
                .authorize(
                    host,
                    &database_url,
                    &config.rollback_rehearsal,
                    &rehearsal_public_key,
                )
                .await,
        )
    };
    Ok(CommandOutcome::success(message)
        .with_data(serde_json::to_value(receipt.map_err(failed)?).map_err(failed)?))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreUpdateLaunchConfig {
    controller_endpoint: String,
    launch_file: std::path::PathBuf,
    schema_evidence: std::path::PathBuf,
    recovery_evidence: std::path::PathBuf,
    tools: InstallerOperationsTools,
}

async fn install_launch_command(
    args: &serde_json::Value,
    recovery: bool,
) -> CliCoreResult<CommandOutcome> {
    let (root, database_ref) = update_target_options(args, false)?;
    let (config_var, key_var) = if recovery {
        (
            "RUSTOK_INSTALL_RECOVERY_LAUNCH_CONFIG",
            "RUSTOK_INSTALL_RECOVERY_LAUNCH_SUPERVISOR_PUBLIC_KEY",
        )
    } else {
        (
            "RUSTOK_INSTALL_UPDATE_LAUNCH_CONFIG",
            "RUSTOK_INSTALL_LAUNCH_SUPERVISOR_PUBLIC_KEY",
        )
    };
    let path = std::env::var_os(config_var)
        .ok_or_else(|| failed(format!("no independently provisioned {config_var}")))?;
    let config: CoreUpdateLaunchConfig = load_provisioned_json(Path::new(&path), config_var)?;
    let supervisor_public_key = std::env::var(key_var)
        .map_err(|_| failed(format!("no independently provisioned {key_var}")))?;
    let database_url = update_database_url(database_ref)?;
    let host = CoreUpdateHost {
        supervisor_public_key: &supervisor_public_key,
        instance_root: Path::new(&root),
        recovery_file: config.recovery_evidence,
        tools: config.tools,
        controller: update_controller(config.controller_endpoint)?,
    };
    let handoff = if recovery {
        authorize_core_recovery_launch_file(
            host,
            &database_url,
            &config.launch_file,
            &config.schema_evidence,
        )
        .await
    } else {
        authorize_core_update_launch_file(
            host,
            &database_url,
            &config.launch_file,
            &config.schema_evidence,
        )
        .await
    }
    .map_err(failed)?;
    Ok(CommandOutcome::success("").with_data(serde_json::to_value(handoff).map_err(failed)?))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreUpdateWorkersConfig {
    controller_endpoint: String,
    workers: CoreUpdateWorkers,
    recovery_evidence: std::path::PathBuf,
    tools: InstallerOperationsTools,
}

async fn install_workers_command(
    args: &serde_json::Value,
    recovery: bool,
) -> CliCoreResult<CommandOutcome> {
    let (root, database_ref) = update_target_options(args, false)?;
    let (config_var, key_var) = if recovery {
        (
            "RUSTOK_INSTALL_RECOVERY_WORKERS_CONFIG",
            "RUSTOK_INSTALL_RECOVERY_WORKERS_SUPERVISOR_PUBLIC_KEY",
        )
    } else {
        (
            "RUSTOK_INSTALL_UPDATE_WORKERS_CONFIG",
            "RUSTOK_INSTALL_WORKERS_SUPERVISOR_PUBLIC_KEY",
        )
    };
    let path = std::env::var_os(config_var)
        .ok_or_else(|| failed(format!("no independently provisioned {config_var}")))?;
    let config: CoreUpdateWorkersConfig = load_provisioned_json(Path::new(&path), config_var)?;
    let supervisor_public_key = std::env::var(key_var)
        .map_err(|_| failed(format!("no independently provisioned {key_var}")))?;
    let database_url = update_database_url(database_ref)?;
    let host = CoreUpdateHost {
        supervisor_public_key: &supervisor_public_key,
        instance_root: Path::new(&root),
        recovery_file: config.recovery_evidence,
        tools: config.tools,
        controller: update_controller(config.controller_endpoint)?,
    };
    let handoff = if recovery {
        config.workers.authorize_recovery(host, &database_url).await
    } else {
        config.workers.authorize(host, &database_url).await
    }
    .map_err(failed)?;
    Ok(CommandOutcome::success("").with_data(serde_json::to_value(handoff).map_err(failed)?))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreUpdateTrafficConfig {
    controller_endpoint: String,
    placement: rustok_installer::InstancePlacement,
    target: CoreInstallTarget,
    tools: InstallerOperationsTools,
    observation_file: std::path::PathBuf,
    traffic_file: std::path::PathBuf,
}

async fn install_traffic_command(
    args: &serde_json::Value,
    inspect: bool,
    recovery: bool,
) -> CliCoreResult<CommandOutcome> {
    let (root, reference) = update_target_options(args, false)?;
    let (config_var, key_var) = if recovery {
        (
            "RUSTOK_INSTALL_RECOVERY_TRAFFIC_CONFIG",
            "RUSTOK_INSTALL_RECOVERY_TRAFFIC_SUPERVISOR_PUBLIC_KEY",
        )
    } else {
        (
            "RUSTOK_INSTALL_UPDATE_TRAFFIC_CONFIG",
            "RUSTOK_INSTALL_TRAFFIC_SUPERVISOR_PUBLIC_KEY",
        )
    };
    let path = std::env::var_os(config_var)
        .ok_or_else(|| failed(format!("no independently provisioned {config_var}")))?;
    let config: CoreUpdateTrafficConfig = load_provisioned_json(Path::new(&path), config_var)?;
    let url = update_database_url(reference)?;
    let host = CoreUpdateTrafficHost {
        instance_root: Path::new(&root),
        placement: &config.placement,
        target: &config.target,
        tools: config.tools,
        controller: update_controller(config.controller_endpoint)?,
    };
    let data = if inspect {
        let observation =
            load_provisioned_json(&config.observation_file, "native readiness observation")?;
        let plan = if recovery {
            host.inspect_recovery(&url, &observation).await
        } else {
            host.inspect(&url, &observation).await
        }
        .map_err(failed)?;
        serde_json::to_value(plan)
    } else {
        let key = std::env::var(key_var)
            .map_err(|_| failed(format!("no independently provisioned {key_var}")))?;
        let evidence: CoreUpdateTraffic =
            load_provisioned_json(&config.traffic_file, "native traffic evidence")?;
        let handoff = if recovery {
            evidence.authorize_recovery(host, &url, &key).await
        } else {
            evidence.authorize(host, &url, &key).await
        }
        .map_err(failed)?;
        serde_json::to_value(handoff)
    };
    Ok(CommandOutcome::success("").with_data(data.map_err(failed)?))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreUpdateIngressConfig {
    controller_endpoint: String,
    placement: rustok_installer::InstancePlacement,
    target: CoreInstallTarget,
    tools: InstallerOperationsTools,
    request_file: std::path::PathBuf,
    ingress_file: std::path::PathBuf,
}

async fn install_ingress_command(
    args: &serde_json::Value,
    inspect: bool,
    recovery: bool,
) -> CliCoreResult<CommandOutcome> {
    let (root, reference) = update_target_options(args, false)?;
    let (config_var, key_var) = if recovery {
        (
            "RUSTOK_INSTALL_RECOVERY_INGRESS_CONFIG",
            "RUSTOK_INSTALL_RECOVERY_INGRESS_SUPERVISOR_PUBLIC_KEY",
        )
    } else {
        (
            "RUSTOK_INSTALL_UPDATE_INGRESS_CONFIG",
            "RUSTOK_INSTALL_INGRESS_SUPERVISOR_PUBLIC_KEY",
        )
    };
    let path = std::env::var_os(config_var)
        .ok_or_else(|| failed(format!("no independently provisioned {config_var}")))?;
    let config: CoreUpdateIngressConfig = load_provisioned_json(Path::new(&path), config_var)?;
    let url = update_database_url(reference)?;
    let host = CoreUpdateTrafficHost {
        instance_root: Path::new(&root),
        placement: &config.placement,
        target: &config.target,
        tools: config.tools,
        controller: update_controller(config.controller_endpoint)?,
    };
    let data = if inspect {
        let request = load_provisioned_json(&config.request_file, "native ingress request")?;
        let plan = if recovery {
            inspect_core_recovery_ingress(host, &url, &request).await
        } else {
            inspect_core_update_ingress(host, &url, &request).await
        }
        .map_err(failed)?;
        serde_json::to_value(plan)
    } else {
        let key = std::env::var(key_var)
            .map_err(|_| failed(format!("no independently provisioned {key_var}")))?;
        let evidence: CoreUpdateIngress =
            load_provisioned_json(&config.ingress_file, "native ingress evidence")?;
        let handoff = if recovery {
            evidence.authorize_recovery(host, &url, &key).await
        } else {
            evidence.authorize(host, &url, &key).await
        }
        .map_err(failed)?;
        serde_json::to_value(handoff)
    };
    Ok(CommandOutcome::success("").with_data(data.map_err(failed)?))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreRecoveryCutoverConfig {
    controller_endpoint: String,
    placement: rustok_installer::InstancePlacement,
    target: CoreInstallTarget,
    tools: InstallerOperationsTools,
    node_id: Uuid,
    receipt_file: std::path::PathBuf,
    cutover_file: std::path::PathBuf,
}

async fn install_recovery_cutover_command(
    args: &serde_json::Value,
    inspect: bool,
) -> CliCoreResult<CommandOutcome> {
    let (root, reference) = update_target_options(args, false)?;
    let path = std::env::var_os("RUSTOK_INSTALL_RECOVERY_CUTOVER_CONFIG").ok_or_else(|| {
        failed("no independently provisioned RUSTOK_INSTALL_RECOVERY_CUTOVER_CONFIG")
    })?;
    let config: CoreRecoveryCutoverConfig =
        load_provisioned_json(Path::new(&path), "RUSTOK_INSTALL_RECOVERY_CUTOVER_CONFIG")?;
    let url = update_database_url(reference)?;
    let host = CoreUpdateTrafficHost {
        instance_root: Path::new(&root),
        placement: &config.placement,
        target: &config.target,
        tools: config.tools,
        controller: update_controller(config.controller_endpoint)?,
    };
    let receipt =
        load_provisioned_json(&config.receipt_file, "Recovery ingress observation receipt")?;
    let data = if inspect {
        serde_json::to_value(
            inspect_core_recovery_cutover(host, &url, &receipt, config.node_id)
                .await
                .map_err(failed)?,
        )
    } else {
        let key = std::env::var("RUSTOK_INSTALL_RECOVERY_CUTOVER_PUBLIC_KEY").map_err(|_| {
            failed("no independently provisioned RUSTOK_INSTALL_RECOVERY_CUTOVER_PUBLIC_KEY")
        })?;
        let evidence: CoreRecoveryCutover =
            load_provisioned_json(&config.cutover_file, "signed Recovery cutover intent")?;
        if evidence.payload.node_id != config.node_id {
            return Err(failed(
                "signed Recovery intent differs from the provisioned node",
            ));
        }
        serde_json::to_value(
            evidence
                .check(host, &url, &receipt, &key)
                .await
                .map_err(failed)?,
        )
    };
    Ok(CommandOutcome::success("").with_data(data.map_err(failed)?))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreUpdateServingConfig {
    controller_endpoint: String,
    placement: rustok_installer::InstancePlacement,
    target: CoreInstallTarget,
    tools: InstallerOperationsTools,
    node_id: Uuid,
    receipt_file: std::path::PathBuf,
    serving_file: std::path::PathBuf,
}

async fn install_serving_command(
    args: &serde_json::Value,
    inspect: bool,
    recovery: bool,
) -> CliCoreResult<CommandOutcome> {
    let (root, reference) = update_target_options(args, false)?;
    let config_name = if recovery {
        "RUSTOK_INSTALL_RECOVERY_SERVING_CONFIG"
    } else {
        "RUSTOK_INSTALL_UPDATE_SERVING_CONFIG"
    };
    let path = std::env::var_os(config_name)
        .ok_or_else(|| failed(format!("no independently provisioned {config_name}")))?;
    let config: CoreUpdateServingConfig = load_provisioned_json(Path::new(&path), config_name)?;
    let url = update_database_url(reference)?;
    let host = CoreUpdateTrafficHost {
        instance_root: Path::new(&root),
        placement: &config.placement,
        target: &config.target,
        tools: config.tools,
        controller: update_controller(config.controller_endpoint)?,
    };
    let receipt =
        load_provisioned_json(&config.receipt_file, "native ingress observation receipt")?;
    let data = if inspect && recovery {
        serde_json::to_value(
            inspect_core_recovery_cutover(host, &url, &receipt, config.node_id)
                .await
                .map_err(failed)?,
        )
    } else if inspect {
        serde_json::to_value(
            inspect_core_update_serving(host, &url, &receipt, config.node_id)
                .await
                .map_err(failed)?,
        )
    } else if recovery {
        let key = std::env::var("RUSTOK_INSTALL_RECOVERY_SERVING_SUPERVISOR_PUBLIC_KEY").map_err(|_| failed("no independently provisioned RUSTOK_INSTALL_RECOVERY_SERVING_SUPERVISOR_PUBLIC_KEY"))?;
        let evidence: CoreRecoveryServing =
            load_provisioned_json(&config.serving_file, "Recovery serving evidence")?;
        if evidence.payload.node_id != config.node_id || evidence.payload.receipt != receipt {
            return Err(failed(
                "signed Recovery serving approval differs from the provisioned node receipt",
            ));
        }
        serde_json::to_value(evidence.authorize(host, &url, &key).await.map_err(failed)?)
    } else {
        let key = std::env::var("RUSTOK_INSTALL_SERVING_SUPERVISOR_PUBLIC_KEY").map_err(|_| {
            failed("no independently provisioned RUSTOK_INSTALL_SERVING_SUPERVISOR_PUBLIC_KEY")
        })?;
        let evidence: CoreUpdateServing =
            load_provisioned_json(&config.serving_file, "native serving evidence")?;
        if evidence.payload.node_id != config.node_id || evidence.payload.receipt != receipt {
            return Err(failed(
                "signed serving approval differs from the provisioned node receipt",
            ));
        }
        serde_json::to_value(evidence.authorize(host, &url, &key).await.map_err(failed)?)
    };
    Ok(CommandOutcome::success("").with_data(data.map_err(failed)?))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CoreUpdateActivationConfig {
    controller_endpoint: String,
    placement: rustok_installer::InstancePlacement,
    target: CoreInstallTarget,
    tools: InstallerOperationsTools,
    node_id: Uuid,
    rollout_id: Uuid,
    lease_key: Uuid,
    activation_file: std::path::PathBuf,
}

async fn install_activation_command(
    args: &serde_json::Value,
    inspect: bool,
    recovery: bool,
) -> CliCoreResult<CommandOutcome> {
    let (root, reference) = update_target_options(args, false)?;
    let config_name = if recovery {
        "RUSTOK_INSTALL_RECOVERY_ACTIVATION_CONFIG"
    } else {
        "RUSTOK_INSTALL_UPDATE_ACTIVATION_CONFIG"
    };
    let path = std::env::var_os(config_name)
        .ok_or_else(|| failed(format!("no independently provisioned {config_name}")))?;
    let config: CoreUpdateActivationConfig = load_provisioned_json(Path::new(&path), config_name)?;
    let approval = if inspect {
        None
    } else {
        let key_name = if recovery {
            "RUSTOK_INSTALL_RECOVERY_ACTIVATION_SUPERVISOR_PUBLIC_KEY"
        } else {
            "RUSTOK_INSTALL_ACTIVATION_SUPERVISOR_PUBLIC_KEY"
        };
        let key = std::env::var(key_name)
            .map_err(|_| failed(format!("no independently provisioned {key_name}")))?;
        let evidence: CoreUpdateActivation =
            load_provisioned_json(&config.activation_file, "native activation evidence")?;
        if evidence.payload.node_id != config.node_id
            || evidence.payload.rollout_id != config.rollout_id
            || evidence.payload.lease_key != config.lease_key
        {
            return Err(failed(
                "signed activation does not match the provisioned node and lease",
            ));
        }
        Some((evidence, key))
    };
    let url = update_database_url(reference)?;
    let host = CoreUpdateTrafficHost {
        instance_root: Path::new(&root),
        placement: &config.placement,
        target: &config.target,
        tools: config.tools,
        controller: update_controller(config.controller_endpoint)?,
    };
    let data = match approval {
        Some((evidence, key)) if recovery => serde_json::to_value(
            evidence
                .authorize_recovery(host, &url, &key)
                .await
                .map_err(failed)?,
        ),
        Some((evidence, key)) => {
            serde_json::to_value(evidence.authorize(host, &url, &key).await.map_err(failed)?)
        }
        None if recovery => serde_json::to_value(
            inspect_core_recovery_activation(
                host,
                &url,
                config.rollout_id,
                config.lease_key,
                config.node_id,
            )
            .await
            .map_err(failed)?,
        ),
        None => serde_json::to_value(
            inspect_core_update_activation(
                host,
                &url,
                config.rollout_id,
                config.lease_key,
                config.node_id,
            )
            .await
            .map_err(failed)?,
        ),
    };
    Ok(CommandOutcome::success("").with_data(data.map_err(failed)?))
}

impl std::fmt::Debug for InstallerCommandProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InstallerCommandProvider")
            .finish_non_exhaustive()
    }
}

pub fn command_provider(runtime: &RuntimeComposition) -> Box<dyn CommandProvider> {
    Box::new(InstallerCommandProvider::new(runtime.clone()))
}

#[async_trait::async_trait]
impl CommandProvider for InstallerCommandProvider {
    fn commands(&self) -> Vec<CommandDescriptor> {
        vec![
            CommandDescriptor::new("seed", "apply", "Apply a typed tenant seed profile")
                .with_dry_run(),
            CommandDescriptor::new(
                "starter",
                "import",
                "Import a starter blueprint package into a tenant",
            )
            .with_dry_run(),
            CommandDescriptor::new(
                "install",
                "plan",
                "Validate and render a redacted installer plan without database access",
            )
            .with_explicit_target(),
            CommandDescriptor::new(
                "install",
                "observe-backup-composition",
                "Export exact linked registry and migration inventory without database access",
            )
            .with_explicit_target(),
            CommandDescriptor::new(
                "install",
                "inspect-backup-target",
                "Compare a signed target release to the linked recovery migration inventory without database access",
            )
            .with_explicit_target(),
            CommandDescriptor::new(
                "install",
                "preflight",
                "Validate installer policy without database access or mutation",
            )
            .with_explicit_target(),
            CommandDescriptor::new(
                "install",
                "apply",
                "Apply the typed installer plan through the shared executor",
            )
            .with_explicit_target()
            .with_dry_run(),
            CommandDescriptor::new(
                "install",
                "update-stage",
                "Queue one independently authorized update for preparation only",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-drain-plan", "Read the exact prepared monolith drain plan",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-maintenance", "Register one independently signed predecessor stop window",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-drain-plan", "Read the retained rollback target and live incumbent PID",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-maintenance", "Register an independently signed rollback stop decision",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-launch-plan", "Read the exact successor plan after the recorded stop",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-launch", "Authorize one signed paused successor boot and emit its local handoff",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-launch-plan", "Read the exact retained artifact and confirmed Recovery exit",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-launch", "Register independently signed paused Recovery launch; does not start it",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-worker-plan", "Read the exact confirmed successor PID for worker authorization",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-workers", "Authorize one signed worker start and emit its local handoff",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-worker-plan", "Read the exact confirmed retained PID for Recovery worker authorization",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-workers", "Record one independently signed Recovery worker grant without starting workers",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-traffic-plan", "Read the exact owner plan for a fresh successor readiness observation",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-traffic", "Authorize one signed successor loopback traffic window",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-traffic-plan", "Inspect the exact healthy Recovery loopback observation",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-traffic", "Record an independently signed Recovery loopback grant without opening routes",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-ingress-plan", "Read the exact owner publication plan after local traffic is consumed",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-ingress", "Authorize one signed temporary loopback ingress publication",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-ingress-plan", "Inspect a distinct Recovery ingress port within its consumed loopback window",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-ingress", "Register a separate signed Recovery ingress grant without publishing a listener",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-cutover-plan", "Inspect the exact live Recovery ingress observation for an independent switch decision",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "recovery-cutover-check", "Verify a separately signed Recovery switch intent without changing traffic or release state",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-serving-plan", "Read the exact current owner receipt and executor for a serving decision",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-serving", "Authorize one signed renewable successor serving lease",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-activate-plan", "Read the current compatible successor and its renewed serving observation",
            ).with_explicit_target(),
            CommandDescriptor::new(
                "install", "update-activate", "Activate the exact successor with an independent signed decision",
            ).with_explicit_target(),
            CommandDescriptor::new("install", "recovery-serving-plan", "Read the exact healthy Recovery bridge for a separate serving decision").with_explicit_target(),
            CommandDescriptor::new("install", "recovery-serving", "Authorize one signed renewable Recovery serving lease").with_explicit_target(),
            CommandDescriptor::new("install", "recovery-activate-plan", "Read the retained process's current renewed Recovery generation").with_explicit_target(),
            CommandDescriptor::new("install", "recovery-activate", "Activate the exact retained release with an independent signed Recovery decision").with_explicit_target(),
            CommandDescriptor::new(
                "install",
                "status",
                "Read redacted installer session and receipt evidence by ID or latest",
            ),
        ]
    }

    async fn execute(&self, request: CommandRequest) -> CliCoreResult<CommandOutcome> {
        match (request.namespace.as_str(), request.name.as_str()) {
            ("install", "plan") => return install_plan_command(&request.args),
            ("install", "observe-backup-composition") => {
                return backup_target::observe_command(&request.args);
            }
            ("install", "inspect-backup-target") => {
                return backup_target::inspect_command(&request.args);
            }
            ("install", "preflight") => {
                return install_preflight_command(&request.args, &self.selected_deployment()?);
            }
            ("install", "apply") => {
                return self
                    .install_apply_command(&request.args, request.dry_run)
                    .await;
            }
            ("install", "update-stage") => {
                return install_update_preparation_command(
                    &request.args,
                    UpdatePreparationCommand::Stage,
                )
                .await;
            }
            ("install", "update-drain-plan") => {
                return install_update_preparation_command(
                    &request.args,
                    UpdatePreparationCommand::DrainPlan,
                )
                .await;
            }
            ("install", "update-maintenance") => {
                return install_update_maintenance_command(&request.args, false).await;
            }
            ("install", "recovery-drain-plan") => {
                return install_recovery_plan_command(&request.args, RecoveryPlanCommand::Drain)
                    .await;
            }
            ("install", "recovery-maintenance") => {
                return install_update_maintenance_command(&request.args, true).await;
            }
            ("install", "update-launch-plan") => {
                return install_update_preparation_command(
                    &request.args,
                    UpdatePreparationCommand::LaunchPlan,
                )
                .await;
            }
            ("install", "update-launch") => {
                return install_launch_command(&request.args, false).await;
            }
            ("install", "recovery-launch-plan") => {
                return install_recovery_plan_command(&request.args, RecoveryPlanCommand::Launch)
                    .await;
            }
            ("install", "recovery-launch") => {
                return install_launch_command(&request.args, true).await;
            }
            ("install", "update-worker-plan") => {
                return install_update_preparation_command(
                    &request.args,
                    UpdatePreparationCommand::WorkerPlan,
                )
                .await;
            }
            ("install", "update-workers") => {
                return install_workers_command(&request.args, false).await;
            }
            ("install", "recovery-worker-plan") => {
                return install_recovery_plan_command(&request.args, RecoveryPlanCommand::Workers)
                    .await;
            }
            ("install", "recovery-workers") => {
                return install_workers_command(&request.args, true).await;
            }
            ("install", "update-traffic-plan") => {
                return install_traffic_command(&request.args, true, false).await;
            }
            ("install", "update-traffic") => {
                return install_traffic_command(&request.args, false, false).await;
            }
            ("install", "recovery-traffic-plan") => {
                return install_traffic_command(&request.args, true, true).await;
            }
            ("install", "recovery-traffic") => {
                return install_traffic_command(&request.args, false, true).await;
            }
            ("install", "update-ingress-plan") => {
                return install_ingress_command(&request.args, true, false).await;
            }
            ("install", "update-ingress") => {
                return install_ingress_command(&request.args, false, false).await;
            }
            ("install", "recovery-cutover-plan") => {
                return install_recovery_cutover_command(&request.args, true).await;
            }
            ("install", "recovery-cutover-check") => {
                return install_recovery_cutover_command(&request.args, false).await;
            }
            ("install", "recovery-ingress-plan") => {
                return install_ingress_command(&request.args, true, true).await;
            }
            ("install", "recovery-ingress") => {
                return install_ingress_command(&request.args, false, true).await;
            }
            ("install", "update-serving-plan") => {
                return install_serving_command(&request.args, true, false).await;
            }
            ("install", "update-serving") => {
                return install_serving_command(&request.args, false, false).await;
            }
            ("install", "update-activate-plan") => {
                return install_activation_command(&request.args, true, false).await;
            }
            ("install", "update-activate") => {
                return install_activation_command(&request.args, false, false).await;
            }
            ("install", "recovery-serving-plan") => {
                return install_serving_command(&request.args, true, true).await;
            }
            ("install", "recovery-serving") => {
                return install_serving_command(&request.args, false, true).await;
            }
            ("install", "recovery-activate-plan") => {
                return install_activation_command(&request.args, true, true).await;
            }
            ("install", "recovery-activate") => {
                return install_activation_command(&request.args, false, true).await;
            }
            ("install", "status") => return self.install_status_command(&request.args).await,
            ("starter", "import") => {
                return self
                    .starter_import_command(&request.args, request.dry_run)
                    .await;
            }
            ("seed", "apply") => {}
            _ => {
                return Err(CliCoreError::UnknownCommand {
                    namespace: request.namespace,
                    name: request.name,
                });
            }
        }
        let options = &request.args["options"];
        let seed_environment = option(options, "environment")
            .as_deref()
            .map(InstallEnvironment::parse_cli_value)
            .transpose()
            .map_err(input)?
            .ok_or_else(|| {
                input("seed apply requires an explicit --environment (local, demo, or test)")
            })?;
        if seed_environment.is_production() {
            return Err(input(
                "seed apply is not allowed for production installations; use install apply",
            ));
        }

        let profile = option(options, "profile")
            .as_deref()
            .map(SeedProfile::parse_cli_value)
            .transpose()
            .map_err(input)?
            .unwrap_or(SeedProfile::Dev);
        // Demo environments provision the built-in demonstration by default;
        // local/test profiles keep explicit opt-in and production is rejected above.
        let starter_name = option(options, "starter").or_else(|| {
            (seed_environment == InstallEnvironment::Demo && profile == SeedProfile::Dev)
                .then(|| "default".to_owned())
        });
        let starter_name = match starter_name.as_deref() {
            Some("default") => Some("default"),
            Some("none") | None => None,
            Some(name) => return Err(input(format!("Unknown starter blueprint: {name}"))),
        };

        let registry = rustok_distribution::build_registry();
        let enabled_modules = csv_option(options, "enable_modules");
        let disabled_modules = csv_option(options, "disable_modules");
        ModuleSelection {
            enable: enabled_modules.clone(),
            disable: disabled_modules.clone(),
        }
        .validate_admitted(
            |slug| registry.contains(slug),
            |slug| registry.is_core(slug),
        )
        .map_err(input)?;

        if request.dry_run {
            return Ok(CommandOutcome::success(
                "Seed profile validated; dry run does not mutate state.",
            )
            .with_data(serde_json::json!({
                "environment": seed_environment.as_str(),
                "profile": profile,
                "starter": starter_name,
                "enabled_modules": enabled_modules,
                "disabled_modules": disabled_modules,
            })));
        }

        let host = self
            .runtime
            .require_host()
            .map_err(|error| failed(error.to_string()))?;
        let db = db_clone(host);
        let password = option(options, "password")
            .or_else(|| environment("SEED_ADMIN_PASSWORD"))
            .or_else(|| environment("SUPERADMIN_PASSWORD"))
            .ok_or_else(|| {
                input("seed apply requires --password, SEED_ADMIN_PASSWORD, or SUPERADMIN_PASSWORD")
            })?;
        let tenant = SeedTenantRequest {
            name: option(options, "tenant_name").unwrap_or_else(|| "Demo Workspace".to_string()),
            slug: option(options, "tenant_slug").unwrap_or_else(|| "demo".to_string()),
            domain: option(options, "tenant_domain"),
        };
        let admin = Some(SeedUserRequest {
            tenant_id: uuid::Uuid::nil(),
            email: option(options, "email").unwrap_or_else(|| "admin@demo.local".to_string()),
            name: option(options, "name").unwrap_or_else(|| "Super Admin".to_string()),
            password: password.clone(),
        });
        let ports =
            SeaOrmInstallerBootstrapPorts::new(db.clone(), &registry, enabled_modules.clone());
        let result = execute_seed_profile(
            SeedExecutionRequest {
                profile: if profile.imports_demo_data() {
                    SeedProfile::Minimal
                } else {
                    profile
                },
                tenant,
                enabled_modules,
                disabled_modules,
                admin,
                demo_customer_password: None,
                actor: "rustok-cli seed apply".to_string(),
                seed_data_path: option(options, "seed_data_path"),
                continue_on_content_error: option(options, "continue_on_content_error")
                    .and_then(|value| value.parse::<bool>().ok())
                    .or_else(|| {
                        options
                            .get("continue_on_content_error")
                            .and_then(|v| v.as_bool())
                    })
                    .unwrap_or(false),
            },
            &ports,
            &ports,
            &ports,
            None,
        )
        .await
        .map_err(failed)?;

        let starter_report = if starter_name.is_some() {
            let enabled = ports
                .enabled_modules(result.tenant.id)
                .await
                .map_err(failed)?;
            let event_bus = runtime_publisher(host).await.map_err(failed)?;
            let engine = starter_engine(host, event_bus).map_err(failed)?;
            let mut security = rustok_core::SecurityContext::system();
            security.user_id = Some(
                result
                    .admin
                    .as_ref()
                    .ok_or_else(|| failed("starter import requires the provisioned administrator"))?
                    .id,
            );
            let (eligible_modules, report) = engine
                .import_enabled_defaults(result.tenant.id, &security, &enabled)
                .await
                .map_err(failed)?;
            Some(serde_json::json!({"eligible_modules": eligible_modules, "report": report}))
        } else {
            None
        };

        Ok(
            CommandOutcome::success("Seed profile applied").with_data(serde_json::json!({
                "tenant_id": result.tenant.id,
                "tenant_slug": result.tenant.slug,
                "enabled_modules": result.enabled_modules,
                "starter": starter_report,
            })),
        )
    }
}

impl InstallerCommandProvider {
    async fn install_apply_command(
        &self,
        args: &serde_json::Value,
        dry_run: bool,
    ) -> CliCoreResult<CommandOutcome> {
        let deployment = self.selected_deployment()?;
        let deployment_available = deployment.supports_distribution_deployment();
        if !dry_run && !deployment_available {
            return Err(failed(format!(
                "{DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE}: {DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE}"
            )));
        }
        let plan = parse_install_plan(args, Some(dry_run))?;
        let requested_session_id = Uuid::new_v4();
        let apply_options = parse_apply_options(args, requested_session_id)?;
        let report = rustok_installer::evaluate_preflight_with_host_capabilities(
            &plan,
            deployment_available,
            SeaOrmInstallerPorts::event_delivery_available(plan.topology.event_delivery),
        );
        if dry_run || !report.passed() {
            return Ok(render_install_preflight(&plan, report, dry_run));
        }

        let registry = rustok_distribution::build_registry();
        let importer = CliStarterDemoImporter;
        let composition = rustok_distribution::composition_identity();
        let static_settings = InstallerStaticModuleSettings::new(
            rustok_installer::InstallComposition {
                revision: composition.revision,
                hash: composition.hash,
            },
            rustok_distribution::compiled_module_settings_schemas(),
        );
        let ports = SeaOrmInstallerApplyPorts::new(&registry)
            .with_deployment(deployment)
            .with_static_settings(&static_settings)
            .with_demo_importer(&importer);
        match execute_install_apply(&ports, plan, apply_options).await {
            Ok(output) => Ok(CommandOutcome::success("Installer apply completed")
                .with_data(serde_json::to_value(output).map_err(failed)?)),
            Err(error) => Ok(render_install_execution_failure(
                &error,
                requested_session_id,
            )),
        }
    }

    async fn install_status_command(
        &self,
        args: &serde_json::Value,
    ) -> CliCoreResult<CommandOutcome> {
        let requested = parse_install_status_session_id(args)?;
        let Ok(host) = self.runtime.require_host() else {
            return Ok(install_status_unavailable(requested));
        };
        let persistence = InstallerPersistenceService::new(db_clone(host));
        let session = match requested {
            Some(id) => persistence.get_session(id).await,
            None => persistence.latest_session().await,
        };
        let session = match session {
            Ok(Some(session)) => session,
            Ok(None) => return Ok(install_status_not_found(requested)),
            Err(_) => return Ok(install_status_unavailable(requested)),
        };
        if requested.is_some_and(|id| session.id != id) {
            return Ok(install_status_invalid_evidence(requested));
        }
        let receipts = match persistence.list_receipts(session.id).await {
            Ok(receipts) => receipts,
            Err(_) => return Ok(install_status_unavailable(requested)),
        };
        match persistence.get_session(session.id).await {
            Ok(Some(observed)) if observed == session => {}
            Ok(_) => {
                return Ok(install_status_failure(
                    requested,
                    "installer_status_changed",
                    "Installer session changed while reading evidence. Inspect it again before acting.",
                ));
            }
            Err(_) => return Ok(install_status_unavailable(requested)),
        }
        let Some(receipts) =
            project_install_status_receipts(session.id, session.attempt_generation, receipts)
        else {
            return Ok(install_status_invalid_evidence(requested));
        };
        let Some(session) = project_install_status_session(&session) else {
            return Ok(install_status_invalid_evidence(requested));
        };
        Ok(
            CommandOutcome::success("Installer status collected").with_data(serde_json::json!({
                "initialized": true,
                "requested_session_id": requested,
                "session_found": true,
                "session": session,
                "receipts": receipts,
            })),
        )
    }

    async fn starter_import_command(
        &self,
        args: &serde_json::Value,
        dry_run: bool,
    ) -> CliCoreResult<CommandOutcome> {
        let options = &args["options"];
        let tenant_slug = option(options, "tenant_slug")
            .or_else(|| option(options, "tenant"))
            .unwrap_or_else(|| "demo".to_string());
        let starter_name = option(options, "blueprint")
            .or_else(|| option(options, "starter"))
            .or_else(|| option(options, "name"))
            .unwrap_or_else(|| "default".to_string());
        let file_path = option(options, "file");
        let built_in = file_path.is_none();

        let blueprint = if let Some(path) = file_path {
            let content = tokio::fs::read_to_string(&path).await.map_err(|err| {
                failed(format!("Failed to read blueprint file `{}`: {}", path, err))
            })?;
            serde_json::from_str::<rustok_starter::StarterBlueprint>(&content).map_err(|err| {
                failed(format!(
                    "Failed to parse blueprint JSON `{}`: {}",
                    path, err
                ))
            })?
        } else if starter_name == "default" {
            rustok_starter::default_starter()
        } else {
            return Err(input(format!(
                "Unknown starter blueprint: {}",
                starter_name
            )));
        };

        if dry_run {
            return Ok(CommandOutcome::success(
                "Starter blueprint validated; dry run does not mutate state.",
            )
            .with_data(serde_json::json!({
                "tenant_slug": tenant_slug,
                "blueprint_id": blueprint.id,
                "blueprint_name": blueprint.name,
                "locale": blueprint.locale,
                "dry_run": true,
            })));
        }

        let host = self
            .runtime
            .require_host()
            .map_err(|error| failed(error.to_string()))?;
        let db = db_clone(host);

        let tenant_service = rustok_tenant::services::TenantService::new(db.clone());
        let tenant = tenant_service
            .get_tenant_by_slug(&tenant_slug)
            .await
            .map_err(|err| failed(format!("Tenant `{}` not found: {}", tenant_slug, err)))?;

        let email = option(options, "email")
            .or_else(|| environment("SUPERADMIN_EMAIL"))
            .unwrap_or_else(|| "admin@demo.local".to_owned());
        let author_id =
            rustok_installer_persistence::verify_installer_admin(&db, tenant.id, &email)
                .await
                .map_err(failed)?;
        let event_bus = runtime_publisher(host).await.map_err(failed)?;
        let engine = starter_engine(host, event_bus).map_err(failed)?;
        let mut security = rustok_core::SecurityContext::system();
        security.user_id = Some(author_id);

        let registry = rustok_distribution::build_registry();
        let ports = SeaOrmInstallerBootstrapPorts::new(db, &registry, Vec::new());
        let enabled = ports.enabled_modules(tenant.id).await.map_err(failed)?;
        let report = if built_in {
            let (_, report) = engine
                .import_enabled_defaults(tenant.id, &security, &enabled)
                .await
                .map_err(failed)?;
            report
        } else {
            if blueprint
                .demo_owner_modules()
                .iter()
                .any(|module| !enabled.contains(module))
            {
                return Err(input(
                    "Starter file includes content for a module not enabled for this tenant",
                ));
            }
            engine
                .import_blueprint(tenant.id, &security, &blueprint)
                .await
                .map_err(failed)?
        };

        Ok(
            CommandOutcome::success("Starter blueprint imported successfully")
                .with_data(serde_json::to_value(&report).map_err(failed)?),
        )
    }
}

struct CliStarterDemoImporter;

#[async_trait::async_trait]
impl InstallDemoPort<sea_orm::DatabaseConnection> for CliStarterDemoImporter {
    fn supports_demo_import(&self) -> bool {
        true
    }

    async fn import_demo(
        &self,
        runtime: &sea_orm::DatabaseConnection,
        verified: &InstallVerificationOutcome,
    ) -> Result<InstallDemoOutcome, InstallExecutionError> {
        let (_, event_bus) = rustok_events_module::database_publisher(runtime)
            .await
            .map_err(|error| InstallExecutionError::new(error.to_string()))?;
        let host = rustok_runtime::HostRuntimeContext::new(runtime.clone());
        let engine = starter_engine(&host, event_bus)
            .map_err(|error| InstallExecutionError::new(error.to_string()))?;
        let mut security = rustok_core::SecurityContext::system();
        security.user_id = Some(verified.admin_user_id);
        let (eligible_modules, report) = engine
            .import_enabled_defaults(verified.tenant_id, &security, &verified.enabled_modules)
            .await
            .map_err(|error| InstallExecutionError::new(error.to_string()))?;
        Ok(InstallDemoOutcome {
            eligible_modules,
            report: serde_json::to_value(report)
                .map_err(|error| InstallExecutionError::new(error.to_string()))?,
        })
    }
}

fn starter_engine(
    host: &rustok_runtime::HostRuntimeContext,
    event_bus: rustok_core::events::TransactionalEventBus,
) -> Result<rustok_starter::StarterEngine, rustok_core::Error> {
    let engine = rustok_starter::StarterEngine::new(db_clone(host), event_bus)
        .with_runtime_taxonomy_ports(host)
        .with_page_builder_host(host);
    #[cfg(any(feature = "content", feature = "full-distribution"))]
    {
        let registry = rustok_distribution::build_registry();
        // CLI bootstrap has the actual distribution registry and may lack a
        // serving host extension map. Register the native build selection
        // explicitly; an existing explicit host withdrawal is never replaced.
        let selected_host = registry
            .build_runtime_extensions()?
            .apply_to_host_runtime(host.clone());
        let mut engine = engine.with_page_builder_host(&selected_host);
        if registry.contains("blog") && registry.contains("taxonomy") {
            let port = host.shared_get().unwrap_or_else(|| {
                rustok_content_orchestration::in_process_blog_taxonomy_port(db_clone(host))
            });
            engine = engine.with_blog_taxonomy_port(port);
        }
        if registry.contains("forum") && registry.contains("taxonomy") {
            let port = host.shared_get().unwrap_or_else(|| {
                rustok_distribution::in_process_forum_taxonomy_port(db_clone(host))
            });
            engine = engine.with_forum_taxonomy_port(port);
        }
        Ok(engine)
    }
    #[cfg(not(any(feature = "content", feature = "full-distribution")))]
    Ok(engine)
}

fn option(options: &serde_json::Value, name: &str) -> Option<String> {
    options
        .get(name)
        .and_then(serde_json::Value::as_str)
        .map(ToString::to_string)
        .filter(|value| !value.trim().is_empty())
}

fn install_plan_command(args: &serde_json::Value) -> CliCoreResult<CommandOutcome> {
    let plan = parse_install_plan(args, None)?;
    plan.topology.validate().map_err(input)?;
    Ok(CommandOutcome::success("Installer plan validated")
        .with_data(serde_json::json!({ "redacted_plan": redact_install_plan(&plan) })))
}

fn install_preflight_command(
    args: &serde_json::Value,
    deployment: &InstallerDeployment,
) -> CliCoreResult<CommandOutcome> {
    let plan = parse_install_plan(args, None)?;
    let report = rustok_installer::evaluate_preflight_with_host_capabilities(
        &plan,
        deployment.supports_distribution_deployment(),
        SeaOrmInstallerPorts::event_delivery_available(plan.topology.event_delivery),
    );
    Ok(render_install_preflight(&plan, report, false))
}

fn parse_install_status_session_id(args: &serde_json::Value) -> CliCoreResult<Option<Uuid>> {
    let options = args["options"]
        .as_object()
        .ok_or_else(|| input("installer status requires a normalized options object"))?;
    if args
        .get("positionals")
        .is_some_and(|values| !values.as_array().is_some_and(Vec::is_empty))
        || options.keys().any(|name| name != "session_id")
    {
        return Err(input("installer status accepts only --session-id"));
    }
    options
        .get("session_id")
        .map(|value| {
            value
                .as_str()
                .and_then(|value| Uuid::parse_str(value).ok())
                .filter(|id| !id.is_nil())
                .ok_or_else(|| input("--session-id must be a non-nil UUID"))
        })
        .transpose()
}

fn install_status_failure(
    requested: Option<Uuid>,
    code: &'static str,
    message: &'static str,
) -> CommandOutcome {
    CommandOutcome::failure(1, message).with_data(serde_json::json!({
        "code": code,
        "requested_session_id": requested,
        "session_found": null,
        "session": null,
        "receipts": null,
    }))
}

fn install_status_unavailable(requested: Option<Uuid>) -> CommandOutcome {
    install_status_failure(
        requested,
        "installer_status_unavailable",
        "Installer status unavailable. Verify the configured target database and installer schema; session absence is not established.",
    )
}

fn install_status_invalid_evidence(requested: Option<Uuid>) -> CommandOutcome {
    install_status_failure(
        requested,
        "installer_status_invalid_evidence",
        "Installer evidence is invalid. Reconcile the configured target before acting.",
    )
}

fn install_status_not_found(requested: Option<Uuid>) -> CommandOutcome {
    match requested {
        Some(id) => CommandOutcome::failure(
            1,
            "Requested installer session was not found on the configured database. This does not prove absence of target effects.",
        )
        .with_data(serde_json::json!({
            "code": "installer_session_not_found",
            "requested_session_id": id,
            "session_found": false,
            "session": null,
            "receipts": [],
        })),
        None => CommandOutcome::success("Installer has not started").with_data(
            serde_json::json!({
                "initialized": false,
                "requested_session_id": null,
                "session_found": false,
                "session": null,
                "receipts": [],
            }),
        ),
    }
}

// Only typed, bounded facts cross the terminal boundary. The persistence model
// also carries private plan/diagnostic values that must never be printed.
fn project_install_status_session(
    session: &rustok_installer_persistence::entities::install_session::Model,
) -> Option<serde_json::Value> {
    if session.id.is_nil() || session.attempt_generation < 0 {
        return None;
    }
    let status = session
        .status
        .parse::<rustok_installer::InstallState>()
        .ok()?;
    Some(serde_json::json!({
        "id": session.id,
        "tenant_id": session.tenant_id,
        "status": status,
        "attempt_generation": session.attempt_generation,
        "lock_owner_present": session.lock_owner.is_some(),
        "lock_expires_at": session.lock_expires_at,
        "error_recorded": session.error_message.is_some(),
        "created_at": session.created_at,
        "updated_at": session.updated_at,
        "completed_at": session.completed_at,
    }))
}

fn project_install_status_receipts(
    session_id: Uuid,
    attempt_generation: i64,
    receipts: Vec<rustok_installer_persistence::InstallStepReceiptItem>,
) -> Option<Vec<serde_json::Value>> {
    receipts
        .into_iter()
        .map(|receipt| {
            let step: rustok_installer::InstallStep =
                serde_json::from_value(serde_json::Value::String(receipt.step)).ok()?;
            let outcome: rustok_installer::ReceiptOutcome =
                serde_json::from_value(serde_json::Value::String(receipt.outcome)).ok()?;
            if receipt.session_id != session_id
                || receipt.id.is_nil()
                || receipt.attempt_generation < 0
                || receipt.attempt_generation > attempt_generation
                || receipt.input_checksum.len() != 64
                || !receipt
                    .input_checksum
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return None;
            }
            Some(serde_json::json!({
                "id": receipt.id,
                "session_id": receipt.session_id,
                "attempt_generation": receipt.attempt_generation,
                "step": step,
                "outcome": outcome,
                "input_checksum": receipt.input_checksum,
                "created_at": receipt.created_at,
            }))
        })
        .collect()
}

fn render_install_preflight(
    plan: &InstallPlan,
    report: rustok_installer::PreflightReport,
    dry_run: bool,
) -> CommandOutcome {
    let passed = report.passed();
    let outcome = if dry_run {
        CommandOutcome::success("Installer apply dry run completed")
    } else if passed {
        CommandOutcome::success("Installer preflight passed")
    } else {
        CommandOutcome::failure(1, "Installer preflight failed")
    };
    outcome.with_data(serde_json::json!({
        "passed": passed,
        "report": report,
        "redacted_plan": redact_install_plan(plan),
    }))
}

// Preserve the executor owner's recovery classification without exposing
// arbitrary adapter errors, which may contain credentials or database details.
// The requested ID correlates the attempt; it is not proof a session exists.
fn render_install_execution_failure(
    error: &InstallExecutionError,
    requested_session_id: Uuid,
) -> CommandOutcome {
    let requires_recovery = error.requires_recovery();
    let (code, next_action, message) = if requires_recovery {
        (
            "installer_recovery_required",
            "reconcile_target_before_retry",
            "Installer apply requires recovery. Reconcile the exact target, instance marker, session receipts and approved recovery evidence before retrying. Do not assume rollback.",
        )
    } else {
        (
            "installer_execution_refused",
            "review_preflight_and_host_preparation",
            "Installer apply was refused before the recovery-required boundary. Review preflight, local secret availability and trusted host preparation before retrying.",
        )
    };
    CommandOutcome::failure(1, message).with_data(serde_json::json!({
        "code": code,
        "requires_recovery": requires_recovery,
        "requested_session_id": requested_session_id,
        "next_action": next_action,
    }))
}

fn parse_apply_options(
    args: &serde_json::Value,
    requested_session_id: Uuid,
) -> Result<InstallApplyOptions, CliCoreError> {
    let options = &args["options"];
    let lock_ttl_secs = option(options, "lock_ttl_secs")
        .map(|value| {
            value
                .parse::<i64>()
                .map_err(|_| input("--lock-ttl-secs must be an integer number of seconds"))
        })
        .transpose()?
        .unwrap_or(DEFAULT_INSTALL_LOCK_TTL_SECS);
    if !is_valid_install_lock_ttl_secs(lock_ttl_secs) {
        return Err(input(format!(
            "--lock-ttl-secs must be between 1 and {MAX_INSTALL_LOCK_TTL_SECS} seconds"
        )));
    }
    Ok(InstallApplyOptions {
        session_id: Some(requested_session_id),
        lock_owner: build_install_lock_owner(
            option(options, "lock_owner")
                .filter(|label| !label.trim().is_empty())
                .as_deref()
                .or(Some("rustok-cli install apply")),
            Some(requested_session_id),
            Uuid::new_v4(),
        ),
        lock_ttl_secs,
        pg_admin_url: option(options, "pg_admin_url"),
        bootstrap_public_key_base64: option(options, "base_distribution_public_key")
            .or_else(|| environment("RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY")),
    })
}

/// Validate normalized CLI inputs before resolving a receipt or target. An
/// explicitly supplied option is never treated as absent just because its
/// value has the wrong type. Secrets are never included in error messages.
fn validate_install_options(
    args: &serde_json::Value,
    apply_dry_run: Option<bool>,
) -> Result<(), CliCoreError> {
    const TEXT_OPTIONS: &[&str] = &[
        "root",
        "database_url",
        "database_secret_ref",
        "admin_password",
        "admin_password_ref",
        "topology",
        "event_delivery",
        "base_distribution_receipt",
        "base_distribution_public_key",
        "environment",
        "profile",
        "database_engine",
        "tenant_slug",
        "tenant_name",
        "admin_email",
        "enable_modules",
        "disable_modules",
        "seed_profile",
        "secrets_mode",
    ];
    const APPLY_TEXT_OPTIONS: &[&str] = &["lock_owner", "lock_ttl_secs", "pg_admin_url"];
    let options = args["options"]
        .as_object()
        .ok_or_else(|| input("installer requires a normalized options object"))?;
    if args
        .get("positionals")
        .is_some_and(|values| !values.as_array().is_some_and(Vec::is_empty))
    {
        return Err(input("installer plan does not accept positional arguments"));
    }

    for (name, value) in options {
        if TEXT_OPTIONS.contains(&name.as_str())
            || (apply_dry_run.is_some() && APPLY_TEXT_OPTIONS.contains(&name.as_str()))
        {
            if !value.as_str().is_some_and(|text| !text.trim().is_empty()) {
                return Err(input(format!(
                    "installer option --{} requires a nonempty value",
                    name.replace('_', "-")
                )));
            }
        } else if matches!(name.as_str(), "create_database" | "import_demo_data") {
            parse_install_bool(&args["options"], name).map(|_| ())?;
        } else if name == "dry_run" && apply_dry_run == Some(true) && value.as_bool() == Some(true)
        {
            // The normalized runner request is the execution authority.
        } else {
            return Err(input("unsupported or inconsistent installer plan option"));
        }
    }
    Ok(())
}

fn parse_install_bool(
    options: &serde_json::Value,
    name: &str,
) -> Result<Option<bool>, CliCoreError> {
    let Some(value) = options.get(name) else {
        return Ok(None);
    };
    value
        .as_bool()
        .or_else(|| match value.as_str() {
            Some("true") => Some(true),
            Some("false") => Some(false),
            _ => None,
        })
        .map(Some)
        .ok_or_else(|| {
            input(format!(
                "installer option --{} must be true or false",
                name.replace('_', "-")
            ))
        })
}

fn install_module_csv(
    options: &serde_json::Value,
    name: &str,
) -> Result<Vec<String>, CliCoreError> {
    let Some(value) = option(options, name) else {
        return Ok(Vec::new());
    };
    value
        .split(',')
        .map(|part| {
            let slug = part.trim();
            if slug.is_empty() {
                return Err(input("empty installer module selection item"));
            }
            Ok(slug.to_owned())
        })
        .collect()
}

fn validated_install_module_selection(
    options: &serde_json::Value,
) -> Result<ModuleSelection, CliCoreError> {
    let selection = ModuleSelection {
        enable: install_module_csv(options, "enable_modules")?,
        disable: install_module_csv(options, "disable_modules")?,
    };
    let registry = rustok_distribution::build_registry();
    selection
        .validate_admitted(
            |slug| registry.contains(slug),
            |slug| registry.is_core(slug),
        )
        .map_err(input)?;
    Ok(selection)
}

fn parse_install_plan(
    args: &serde_json::Value,
    apply_dry_run: Option<bool>,
) -> Result<InstallPlan, CliCoreError> {
    validate_install_options(args, apply_dry_run)?;
    let options = &args["options"];
    let modules = validated_install_module_selection(options)?;
    let database_url = secret_option(options, "database_url", "database_secret_ref")?;
    let admin_password = secret_option(options, "admin_password", "admin_password_ref")?;
    let topology_mode = option(options, "topology")
        .as_deref()
        .map(InstallTopologyMode::parse_cli_value)
        .transpose()
        .map_err(input)?
        .unwrap_or(InstallTopologyMode::Monolith);
    let composition = rustok_distribution::composition_identity();
    let invocation_dir = std::env::current_dir()
        .map_err(|error| failed(format!("failed to resolve invocation directory: {error}")))?;
    let placement = bind_instance_placement(
        option(options, "root").ok_or_else(|| input("install command requires --root"))?,
        invocation_dir,
    )
    .map_err(|error| input(error.to_string()))?;
    let event_delivery = option(options, "event_delivery")
        .as_deref()
        .map(InstallEventDelivery::parse_cli_value)
        .transpose()
        .map_err(input)?
        .unwrap_or_default();
    let mut topology = InstallTopology::for_mode(topology_mode)
        .with_event_delivery(event_delivery)
        .bind_composition(composition.revision.clone(), composition.hash.clone());
    let receipt_path = option(options, "base_distribution_receipt")
        .or_else(|| environment("RUSTOK_INSTALL_BASE_DISTRIBUTION_RECEIPT"));
    let receipt_public_key = option(options, "base_distribution_public_key")
        .or_else(|| environment("RUSTOK_INSTALL_BASE_DISTRIBUTION_PUBLIC_KEY"));
    let (Some(receipt_path), Some(receipt_public_key)) = (receipt_path, receipt_public_key) else {
        return Err(input(
            "install requires --base-distribution-receipt and --base-distribution-public-key",
        ));
    };
    let receipt =
        load_base_distribution_receipt(receipt_path, &receipt_public_key, chrono::Utc::now())
            .map_err(|_| input("base-distribution receipt could not be verified"))?;
    if receipt.payload().host_composition_revision != composition.revision
        || receipt.payload().host_composition_hash != composition.hash
    {
        return Err(input(
            "signed base-distribution receipt is not compatible with this installer executable",
        ));
    }
    topology = topology.bind_distribution(
        receipt
            .into_binding()
            .map_err(|_| input("base-distribution receipt could not be bound"))?,
    );
    let (seed_profile, import_demo_data) = parse_install_seed_intent(options)?;
    Ok(InstallPlan {
        placement,
        environment: option(options, "environment")
            .as_deref()
            .map(InstallEnvironment::parse_cli_value)
            .transpose()
            .map_err(input)?
            .unwrap_or(InstallEnvironment::Local),
        profile: option(options, "profile")
            .as_deref()
            .map(InstallProfile::parse_cli_value)
            .transpose()
            .map_err(input)?
            .unwrap_or(InstallProfile::DevLocal),
        database: DatabaseConfig {
            engine: option(options, "database_engine")
                .as_deref()
                .map(DatabaseEngine::parse_cli_value)
                .transpose()
                .map_err(input)?
                .unwrap_or(DatabaseEngine::Postgres),
            url: database_url,
            create_if_missing: parse_install_bool(options, "create_database")?.unwrap_or(false),
        },
        tenant: TenantBootstrap {
            slug: option(options, "tenant_slug").unwrap_or_else(|| "demo".to_string()),
            name: option(options, "tenant_name").unwrap_or_else(|| "Demo Workspace".to_string()),
        },
        admin: AdminBootstrap {
            email: option(options, "admin_email").unwrap_or_else(|| "admin@local".to_string()),
            password: admin_password,
        },
        modules,
        topology,
        seed_profile,
        import_demo_data,
        secrets_mode: option(options, "secrets_mode")
            .as_deref()
            .map(SecretMode::parse_cli_value)
            .transpose()
            .map_err(input)?
            .unwrap_or(SecretMode::Env),
    })
}

fn secret_option(
    options: &serde_json::Value,
    plaintext_name: &str,
    reference_name: &str,
) -> Result<SecretValue, CliCoreError> {
    if options.get(plaintext_name).is_some() && options.get(reference_name).is_some() {
        return Err(input(format!(
            "installer options --{} and --{} are mutually exclusive",
            plaintext_name.replace('_', "-"),
            reference_name.replace('_', "-")
        )));
    }
    if let Some(value) = option(options, plaintext_name) {
        return Ok(SecretValue::Plaintext { value });
    }
    if let Some(value) = option(options, reference_name) {
        return SecretRef::parse_cli_value(&value)
            .map(|reference| SecretValue::Reference { reference })
            .map_err(input);
    }
    Err(input(format!(
        "install command requires --{plaintext_name} or --{reference_name}"
    )))
}

fn parse_install_seed_intent(options: &serde_json::Value) -> CliCoreResult<(SeedProfile, bool)> {
    let profile = option(options, "seed_profile")
        .as_deref()
        .map(SeedProfile::parse_cli_value)
        .transpose()
        .map_err(input)?;
    let requested = parse_install_bool(options, "import_demo_data")?;
    // Only an explicit opt-out conflicts with a legacy Dev profile.
    // Content import can be selected alongside Minimal without Dev.
    if profile == Some(SeedProfile::Dev) && requested == Some(false) {
        return Err(input(
            "legacy dev seed_profile conflicts with import_demo_data=false",
        ));
    }
    Ok((
        profile.unwrap_or(SeedProfile::Minimal),
        requested.unwrap_or(false),
    ))
}

fn csv_option(options: &serde_json::Value, name: &str) -> Vec<String> {
    option(options, name)
        .into_iter()
        .flat_map(|value| {
            value
                .split(',')
                .map(str::trim)
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|value| !value.is_empty())
        .collect()
}
fn environment(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}
fn input(message: impl Into<String>) -> CliCoreError {
    CliCoreError::InvalidInput {
        message: message.into(),
    }
}
fn failed(error: impl std::fmt::Display) -> CliCoreError {
    CliCoreError::CommandFailed {
        message: error.to_string(),
    }
}
#[cfg(test)]
mod tests {
    use super::{
        RuntimeComposition, SeedProfile, command_provider, parse_install_plan,
        parse_install_seed_intent,
    };
    use rustok_cli_core::{CliCoreError, CommandRequest};
    use std::path::Path;
    use uuid::Uuid;

    fn signed_base_distribution_receipt(
        now: chrono::DateTime<chrono::Utc>,
    ) -> (
        rustok_modules::ModuleStaticDistributionBootstrapReceipt,
        String,
    ) {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;
        use ed25519_dalek::{Signer, SigningKey};
        use sha2::{Digest, Sha256};

        let signing_key = SigningKey::from_bytes(&[7_u8; 32]);
        let public_key = signing_key.verifying_key().to_bytes();
        let digest_fn = |c: char| format!("sha256:{}", c.to_string().repeat(64));
        let platform_source_digest = digest_fn('1');
        let items = Vec::new();
        let roles = vec![rustok_modules::ModuleStaticDistributionRoleArtifact {
            role: rustok_modules::ModuleStaticDistributionRole::Monolith,
            artifact_digest: digest_fn('2'),
        }];
        let role_set_digest =
            rustok_modules::ModuleStaticDistributionBuildEvidence::role_set_digest(&roles).unwrap();
        let preparation = rustok_modules::ModuleStaticDistributionBootstrapPreparation {
            composition_revision: 1,
            composition_digest: rustok_modules::module_static_distribution_composition_digest(
                &format!("cas://{platform_source_digest}"),
                &platform_source_digest,
                &digest_fn('3'),
                "x86_64-unknown-linux-gnu",
                &items,
            )
            .unwrap(),
            platform_source_reference: format!("cas://{platform_source_digest}"),
            platform_source_digest,
            toolchain_digest: digest_fn('3'),
            build_target: "x86_64-unknown-linux-gnu".to_string(),
            items,
            evidence: rustok_modules::ModuleStaticDistributionBuildEvidence {
                bundle_reference: format!("registry.example/rustok/base@{}", digest_fn('b')),
                bundle_root_digest: digest_fn('b'),
                role_set_digest,
                roles,
                sbom_reference: "oci://base/sbom".to_string(),
                sbom_digest: digest_fn('4'),
                provenance_reference: "oci://base/provenance".to_string(),
                provenance_digest: digest_fn('5'),
                signature_reference: "oci://base/signature".to_string(),
                signature_digest: digest_fn('6'),
                test_evidence_reference: "oci://base/tests".to_string(),
                test_evidence_digest: digest_fn('7'),
            },
            admission: rustok_modules::ModuleStaticDistributionReleaseAdmission {
                verifier_identity: "platform-bootstrap-signer".to_string(),
                policy_revision: "policy@1".to_string(),
                evidence_reference: "oci://base/admission".to_string(),
                evidence_digest: digest_fn('8'),
                signature_verified: true,
                provenance_verified: true,
                sbom_verified: true,
                test_evidence_verified: true,
                dependency_policy_verified: true,
            },
        };
        let composition = rustok_distribution::composition_identity();
        let mut hasher = Sha256::new();
        hasher.update(public_key);
        let signer_key_digest = format!("sha256:{}", hex::encode(hasher.finalize()));

        let payload = rustok_modules::ModuleStaticDistributionBootstrapReceiptPayload {
            contract: rustok_modules::MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT
                .to_string(),
            preparation_id: uuid::Uuid::from_u128(1),
            distribution_release_id: uuid::Uuid::from_u128(2),
            host_composition_revision: composition.revision,
            host_composition_hash: composition.hash,
            preparation,
            migration_plan_digest: digest_fn('d'),
            data_contract_digest: digest_fn('e'),
            signer_key_digest,
            issued_at: now - chrono::Duration::minutes(1),
            expires_at: now + chrono::Duration::hours(1),
        };
        let signature =
            signing_key.sign(&rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap());
        (
            rustok_modules::ModuleStaticDistributionBootstrapReceipt {
                payload,
                signature: STANDARD.encode(signature.to_bytes()),
            },
            STANDARD.encode(public_key),
        )
    }

    fn write_test_receipt() -> (std::path::PathBuf, String) {
        let now = chrono::Utc::now();
        let (receipt, public_key) = signed_base_distribution_receipt(now);
        let path =
            std::env::temp_dir().join(format!("rustok-test-receipt-{}.json", uuid::Uuid::new_v4()));
        std::fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        (path, public_key)
    }

    #[tokio::test]
    async fn backup_target_inspection_binds_signed_release_to_real_linked_inventory() {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use ed25519_dalek::{Signer, SigningKey};
        use rustok_installer::InstallEventDelivery;
        let now = chrono::Utc::now();
        let (mut receipt, public_key) = signed_base_distribution_receipt(now);
        let actual = rustok_installer_persistence::backup_target_inventory_sha256(
            InstallEventDelivery::Outbox,
        )
        .unwrap();
        let path =
            std::env::temp_dir().join(format!("rustok-backup-target-{}.json", Uuid::new_v4()));
        let sign = |receipt: &mut rustok_modules::ModuleStaticDistributionBootstrapReceipt| {
            let signing_key = SigningKey::from_bytes(&[7_u8; 32]);
            receipt.signature = STANDARD.encode(
                signing_key
                    .sign(
                        &rustok_api::manifest_hash::canonical_json_bytes(&receipt.payload).unwrap(),
                    )
                    .to_bytes(),
            );
        };
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);
        let args = |digest: &str, event: &str| {
            serde_json::json!({
                "options": {
                    "event_delivery": event,
                    "target_inventory_sha256": digest,
                    "base_distribution_receipt": path,
                    "base_distribution_public_key": public_key,
                }
            })
        };
        // A valid signature over the existing placeholder digest is insufficient.
        std::fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        let error = provider
            .execute(CommandRequest::new(
                "install",
                "inspect-backup-target",
                args(&actual, "outbox"),
                false,
            ))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("does not bind the linked canonical migration inventory")
        );

        receipt.payload.migration_plan_digest = format!("sha256:{actual}");
        sign(&mut receipt);
        std::fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        let outcome = provider
            .execute(CommandRequest::new(
                "install",
                "inspect-backup-target",
                args(&actual, "outbox"),
                false,
            ))
            .await
            .unwrap();
        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.data["target_inventory_sha256"], actual);
        assert_eq!(
            outcome.data["signed_receipt_digest"],
            receipt.digest().unwrap()
        );
        assert_eq!(outcome.data["execution_authorized"], false);
        assert_eq!(outcome.data["serving_authorized"], false);
        assert_eq!(outcome.data["event_delivery"], "outbox");
        assert!(!outcome.data.to_string().contains(&public_key));
        assert!(!outcome.data.to_string().contains(&receipt.signature));
        assert_eq!(outcome.data["restore_authorized"], false);
        assert!(outcome.data.get("history").is_none());

        // Actual compiler-selected registry and migration inventory. This
        // exercises the new combined read boundary, not a fabricated release
        // or an alternate migration plan. Shared Flex schema is explicitly
        // declared in Core even when the standalone module is not registered.
        use rustok_migrations::{
            InstallationSchema, MigrationOwner,
            execution::{
                CapturedMigration, RestoredHistoryCandidate, RestoredHistoryRequest,
                RestoredTargetModule, assess_restored_installation_binding,
            },
        };
        let inventory = InstallationSchema::Standard.inventory().unwrap();
        let registry = rustok_distribution::build_registry();
        // Observe the actual linked binary before signing or connecting to
        // any database. The same bytes can feed the archive owner directly.
        use sha2::{Digest, Sha256};
        let observe_args = serde_json::json!({"options":{"event_delivery":"outbox"}});
        let observed = provider
            .execute(CommandRequest::new(
                "install",
                "observe-backup-composition",
                observe_args.clone(),
                false,
            ))
            .await
            .unwrap();
        let repeat = provider
            .execute(CommandRequest::new(
                "install",
                "observe-backup-composition",
                observe_args,
                false,
            ))
            .await
            .unwrap();
        assert_eq!(observed.data, repeat.data);
        let result = &observed.data;
        assert_eq!(
            result["composition_revision"],
            outcome.data["composition_revision"]
        );
        assert_eq!(result["composition_hash"], outcome.data["composition_hash"]);
        assert_eq!(result["target_inventory_sha256"], actual);
        let plan_bytes = result["migration_plan_json"].as_str().unwrap().as_bytes();
        let registry_bytes = result["module_registry_json"].as_str().unwrap().as_bytes();
        assert_eq!(
            plan_bytes,
            rustok_migrations::execution::restored_inventory_json(&inventory)
                .unwrap()
                .as_bytes()
        );
        assert_eq!(hex::encode(Sha256::digest(plan_bytes)), actual);
        assert_eq!(
            result["module_registry_sha256"],
            hex::encode(Sha256::digest(registry_bytes))
        );
        assert_eq!(
            result["module_registry_sha256"],
            outcome.data["module_registry_sha256"]
        );
        assert_eq!(
            result["schema_only_contributors"],
            outcome.data["schema_only_contributors"]
        );
        assert!(
            rustok_installer_persistence::observe_backup_composition(
                &rustok_installer::InstallComposition {
                    revision: result["composition_revision"].as_str().unwrap().to_owned(),
                    hash: result["composition_hash"].as_str().unwrap().to_owned(),
                },
                &rustok_core::ModuleRegistry::new(),
                InstallEventDelivery::Outbox,
            )
            .is_err()
        );
        for key in [
            "execution_authorized",
            "restore_authorized",
            "serving_authorized",
        ] {
            assert_eq!(result[key], false);
        }
        // Exercise the actual offline archive evidence reader, not a mirror.
        // The journal here is a fixture of the actual linked inventory, not
        // evidence of a physical source database or source code fingerprint.
        let mut journal_rows: Vec<_> = inventory
            .migrations()
            .iter()
            .map(|name| rustok_backup_archive::AppliedMigration {
                version: name.clone(),
                applied_at: 1,
            })
            .collect();
        journal_rows.sort_by(|a, b| a.version.cmp(&b.version));
        let journal = rustok_backup_archive::MigrationJournal::new(journal_rows).unwrap();
        let evidence_dir = path.with_extension("offline-evidence");
        std::fs::create_dir(&evidence_dir).unwrap();
        std::fs::write(evidence_dir.join("module-registry.json"), registry_bytes).unwrap();
        let observed_plan = evidence_dir.join("migration-plan.json");
        std::fs::write(&observed_plan, plan_bytes).unwrap();
        let evidence = rustok_backup_archive::IdentityEvidence::read(
            &evidence_dir,
            Some(&observed_plan),
            &journal,
        )
        .unwrap()
        .unwrap();
        assert!(evidence.applied_migrations.is_none());
        let observed_registry = evidence.module_registry.unwrap();
        assert_eq!(
            result["module_registry_sha256"],
            observed_registry.report_sha256
        );
        assert_eq!(observed_registry.modules.len(), registry.list().len());
        for (row, module) in observed_registry.modules.iter().zip(registry.list()) {
            assert_eq!(row.slug, module.slug());
            assert_eq!(row.version, module.version().to_string());
            assert_eq!(row.kind == "core", registry.is_core(module.slug()));
        }
        let names =
            rustok_backup_archive::preview_migration_names(&journal, &observed_plan).unwrap();
        assert_eq!(names.target_inventory_sha256, actual);
        assert!(names.target_not_applied.is_empty());
        assert!(names.applied_missing_from_target.is_empty());
        assert!(!names.migration_authorized);
        std::fs::remove_dir_all(&evidence_dir).unwrap();
        for invalid in [
            serde_json::json!({"options":{}}),
            serde_json::json!({"options":{"event_delivery":"unsupported"}}),
            serde_json::json!({"options":{"event_delivery":"outbox","archive_sha256":"wrong"}}),
            serde_json::json!({"options":{"event_delivery":"outbox"},"positionals":["foreign"]}),
        ] {
            assert!(
                provider
                    .execute(CommandRequest::new(
                        "install",
                        "observe-backup-composition",
                        invalid,
                        false,
                    ))
                    .await
                    .is_err()
            );
        }
        if !InstallationSchema::Iggy.is_compiled() {
            assert!(
                provider
                    .execute(CommandRequest::new(
                        "install",
                        "observe-backup-composition",
                        serde_json::json!({"options":{"event_delivery":"iggy"}}),
                        false
                    ))
                    .await
                    .is_err()
            );
        }
        assert!(!observed.data.to_string().contains(&public_key));
        assert!(!observed.data.to_string().contains(&receipt.signature));

        let mut captured = inventory
            .entries()
            .iter()
            .map(|entry| CapturedMigration {
                version: entry.migration.clone(),
                applied_at: 1,
                owner: entry.owner.clone(),
            })
            .collect::<Vec<_>>();
        captured.sort_by(|a, b| a.version.cmp(&b.version));
        let target_modules = registry
            .list()
            .into_iter()
            .map(|module| RestoredTargetModule {
                slug: module.slug().to_owned(),
                version: module.version().to_string(),
                always_on: registry.is_core(module.slug()),
            })
            .collect();
        let schema_only_contributors: Vec<_> = inventory
            .schema_only_contributors()
            .iter()
            .filter(|slug| !registry.contains(slug))
            .cloned()
            .collect();
        assert_eq!(inventory.schema_only_contributors(), ["flex"]);
        if !registry.contains("flex") {
            assert_eq!(schema_only_contributors, ["flex"]);
        }
        let candidate = RestoredHistoryCandidate::new(RestoredHistoryRequest {
            archive_sha256: "a".repeat(64),
            target_manifest_sha256: "b".repeat(64),
            import_acknowledgement_sha256: "c".repeat(64),
            target_inventory_sha256: actual.clone(),
            installation_binding: assess_restored_installation_binding(
                captured.iter().map(|row| row.version.as_str()),
                inventory.migrations().iter().map(String::as_str),
            )
            .unwrap(),
            target_modules,
            source_schema_only_contributors: schema_only_contributors.clone(),
            target_schema_only_contributors: schema_only_contributors.clone(),
            captured,
            excluded_modules: vec![],
            steps: vec![],
        })
        .unwrap();
        let candidate_path = path.with_extension("history.json");
        let history_args = |candidate: &RestoredHistoryCandidate| {
            std::fs::write(&candidate_path, serde_json::to_vec(candidate).unwrap()).unwrap();
            let mut selected = args(&actual, "outbox");
            selected["options"]["history_candidate"] = serde_json::json!(candidate_path);
            selected["options"]["archive_sha256"] =
                serde_json::json!(candidate.request.archive_sha256);
            selected["options"]["target_manifest_sha256"] =
                serde_json::json!(candidate.request.target_manifest_sha256);
            selected["options"]["acknowledge"] =
                serde_json::json!(candidate.acknowledgement_sha256);
            selected
        };
        let selected = history_args(&candidate);
        let verified = provider
            .execute(CommandRequest::new(
                "install",
                "inspect-backup-target",
                selected.clone(),
                false,
            ))
            .await
            .unwrap();
        assert_eq!(
            verified.data["history"]["target_modules"],
            serde_json::json!(candidate.request.target_modules)
        );
        assert_eq!(
            verified.data["history"]["target_schema_only_contributors"],
            serde_json::json!(schema_only_contributors)
        );
        assert_eq!(
            verified.data["history"]["source_schema_only_contributors"],
            serde_json::json!(schema_only_contributors)
        );
        assert_eq!(
            verified.data["history"]["acknowledgement_sha256"],
            candidate.acknowledgement_sha256
        );
        assert_eq!(
            verified.data["history"]["migration_plan"]["pending"],
            serde_json::json!([])
        );
        for key in [
            "execution_authorized",
            "restore_authorized",
            "serving_authorized",
        ] {
            assert_eq!(verified.data[key], false);
            assert_eq!(verified.data["history"][key], false);
        }
        // Exercise a changed-binding candidate with the actual signed linked
        // Core target. Here the predecessor is deliberately synthetic; the
        // physical historical archive test lives in Backup Roundtrip.
        use rustok_migrations::execution::{
            DeclaredInstallationBinding, InstallationBindingTransition, installation_binding,
        };
        let mut predecessor = candidate.request.clone();
        predecessor
            .captured
            .retain(|row| !installation_binding(&row.version));
        let pending = inventory.entries().iter().rev().find(|entry| {
            !installation_binding(&entry.migration)
                && entry.use_transaction != Some(false)
                && !matches!(&entry.owner, MigrationOwner::Module {slug} if schema_only_contributors.contains(slug))
                && !inventory.entries().iter().any(|dependent| dependent.after.contains(&entry.migration))
        }).unwrap().migration.clone();
        predecessor.captured.retain(|row| row.version != pending);
        let past_marker = format!("m20250101_000000_bind_standard_scope_{}", "d".repeat(64));
        assert!(!inventory.migrations().contains(&past_marker));
        predecessor.captured.push(CapturedMigration {
            version: past_marker.clone(),
            applied_at: 123,
            owner: MigrationOwner::Platform,
        });
        predecessor
            .captured
            .sort_by(|a, b| a.version.cmp(&b.version));
        predecessor.steps = vec![pending.clone()];
        predecessor.installation_binding = assess_restored_installation_binding(
            predecessor.captured.iter().map(|row| row.version.as_str()),
            inventory.migrations().iter().map(String::as_str),
        )
        .unwrap();
        assert_eq!(
            predecessor.installation_binding.transition,
            InstallationBindingTransition::StandardScopeChange
        );
        let target_marker = match &predecessor.installation_binding.target {
            DeclaredInstallationBinding::StandardScoped { marker } => Some(marker.clone()),
            DeclaredInstallationBinding::Unmarked => None,
            DeclaredInstallationBinding::Iggy => panic!("Standard inventory cannot be Iggy"),
        };
        let predecessor = RestoredHistoryCandidate::new(predecessor).unwrap();
        let changed = provider
            .execute(CommandRequest::new(
                "install",
                "inspect-backup-target",
                history_args(&predecessor),
                false,
            ))
            .await
            .unwrap();
        assert_eq!(
            changed.data["history"]["installation_binding"]["transition"],
            "standard_scope_change"
        );
        assert_eq!(
            changed.data["history"]["migration_plan"]["pending"],
            serde_json::json!([pending])
        );
        assert_eq!(
            changed.data["history"]["migration_plan"]["retained_source_binding"]["version"],
            past_marker
        );
        assert_eq!(
            changed.data["history"]["migration_plan"]["retained_source_binding"]["applied_at"],
            123
        );
        assert_eq!(
            changed.data["history"]["migration_plan"]["deferred_target_binding"],
            serde_json::json!(target_marker)
        );
        for key in [
            "execution_authorized",
            "restore_authorized",
            "serving_authorized",
        ] {
            assert_eq!(changed.data[key], false);
            assert_eq!(changed.data["history"][key], false);
        }
        let mut false_binding = predecessor.request.clone();
        false_binding.installation_binding = candidate.request.installation_binding.clone();
        let false_binding = RestoredHistoryCandidate::new(false_binding).unwrap();
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    history_args(&false_binding),
                    false
                ))
                .await
                .unwrap_err()
                .to_string()
                .contains("installation binding differs")
        );
        // Rehashing a candidate cannot withdraw the linked shared schema
        // declaration or invent another unregistered contributor.
        if !schema_only_contributors.is_empty() {
            let mut omitted_schema = candidate.request.clone();
            omitted_schema.target_schema_only_contributors.clear();
            let omitted_schema = RestoredHistoryCandidate::new(omitted_schema).unwrap();
            assert!(
                provider
                    .execute(CommandRequest::new(
                        "install",
                        "inspect-backup-target",
                        history_args(&omitted_schema),
                        false,
                    ))
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("schema-only contributors differ")
            );
            let mut excluded_schema = candidate.request.clone();
            excluded_schema.excluded_modules = schema_only_contributors.clone();
            assert!(RestoredHistoryCandidate::new(excluded_schema).is_err());
        }
        let mut invented_schema = candidate.request.clone();
        invented_schema
            .target_schema_only_contributors
            .push("unregistered_fixture".to_owned());
        let invented_schema = RestoredHistoryCandidate::new(invented_schema).unwrap();
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    history_args(&invented_schema),
                    false,
                ))
                .await
                .unwrap_err()
                .to_string()
                .contains("schema-only contributors differ")
        );
        // Restore original private candidate before the remaining selector checks.
        let selected = history_args(&candidate);
        let mut wrong_archive = selected.clone();
        wrong_archive["options"]["archive_sha256"] = serde_json::json!("d".repeat(64));
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    wrong_archive,
                    false,
                ))
                .await
                .unwrap_err()
                .to_string()
                .contains("pre-import candidate differs")
        );
        let mut incomplete = selected.clone();
        incomplete["options"]
            .as_object_mut()
            .unwrap()
            .remove("acknowledge");
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    incomplete,
                    false,
                ))
                .await
                .unwrap_err()
                .to_string()
                .contains("requires --history-candidate")
        );
        // Cache is in the signed composition but has no contributed migration
        // in the selected inventory. A migration-only comparison cannot see
        // its omission or a version substitution.
        assert!(
            !inventory
                .entries()
                .iter()
                .any(|entry| matches!(&entry.owner,
            MigrationOwner::Module {slug} if slug == "cache"))
        );
        let mut omitted = candidate.request.clone();
        omitted
            .target_modules
            .retain(|module| module.slug != "cache");
        omitted.excluded_modules.push("cache".to_owned());
        let omitted = RestoredHistoryCandidate::new(omitted).unwrap();
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    history_args(&omitted),
                    false,
                ))
                .await
                .unwrap_err()
                .to_string()
                .contains("differs from signed linked registry")
        );
        let mut changed_version = candidate.request.clone();
        changed_version
            .target_modules
            .iter_mut()
            .find(|module| module.slug == "cache")
            .unwrap()
            .version = "999.0.0".to_owned();
        let changed_version = RestoredHistoryCandidate::new(changed_version).unwrap();
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    history_args(&changed_version),
                    false,
                ))
                .await
                .unwrap_err()
                .to_string()
                .contains("differs from signed linked registry")
        );
        let mut changed_kind = candidate.request.clone();
        changed_kind
            .target_modules
            .iter_mut()
            .find(|module| module.slug == "cache")
            .unwrap()
            .always_on = false;
        let changed_kind = RestoredHistoryCandidate::new(changed_kind).unwrap();
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    history_args(&changed_kind),
                    false,
                ))
                .await
                .unwrap_err()
                .to_string()
                .contains("differs from signed linked registry")
        );
        std::fs::remove_file(candidate_path).unwrap();

        // CI invokes the actual stock binary using the same valid signed
        // fixture, with deliberately unusable database settings.
        if let Some(dir) = std::env::var_os("RUSTOK_BACKUP_TARGET_CI_DIR") {
            assert_eq!(std::env::var("CI").ok().as_deref(), Some("true"));
            let dir = std::path::PathBuf::from(dir);
            std::fs::write(
                dir.join("backup-target-receipt.json"),
                serde_json::to_vec(&receipt).unwrap(),
            )
            .unwrap();
            std::fs::write(dir.join("backup-target-public-key"), &public_key).unwrap();
            std::fs::write(dir.join("backup-target-inventory"), &actual).unwrap();
        }
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    args(&"0".repeat(64), "outbox"),
                    false
                ))
                .await
                .is_err()
        );
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    args(&actual, "iggy"),
                    false
                ))
                .await
                .is_err()
        );
        let mut wrong_option = args(&actual, "outbox");
        wrong_option["options"]["database_url"] = serde_json::json!("fixture-private-connection");
        let error = provider
            .execute(CommandRequest::new(
                "install",
                "inspect-backup-target",
                wrong_option,
                false,
            ))
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("fixture-private-connection"));

        // Re-signed but different compiled composition must fail independently.
        let original = receipt.clone();
        receipt.payload.host_composition_hash = "f".repeat(64);
        sign(&mut receipt);
        std::fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    args(&actual, "outbox"),
                    false
                ))
                .await
                .unwrap_err()
                .to_string()
                .contains("differs from linked composition")
        );
        // Tampering with a signed digest or an expired signed receipt fails.
        receipt = original.clone();
        receipt.payload.migration_plan_digest = format!("sha256:{}", "e".repeat(64));
        std::fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    args(&actual, "outbox"),
                    false
                ))
                .await
                .is_err()
        );
        receipt = original;
        receipt.payload.issued_at = now - chrono::Duration::hours(2);
        receipt.payload.expires_at = now - chrono::Duration::hours(1);
        sign(&mut receipt);
        std::fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        assert!(
            provider
                .execute(CommandRequest::new(
                    "install",
                    "inspect-backup-target",
                    args(&actual, "outbox"),
                    false
                ))
                .await
                .is_err()
        );
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn seed_apply_requires_explicit_non_production_environment_in_dry_run() {
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);

        let missing_environment = provider
            .execute(CommandRequest {
                namespace: "seed".to_string(),
                name: "apply".to_string(),
                args: serde_json::json!({
                    "options": {
                        "profile": "dev"
                    }
                }),
                dry_run: true,
            })
            .await
            .expect_err("seed apply must require explicit environment");
        assert!(
            missing_environment
                .to_string()
                .contains("explicit --environment")
        );

        let production = provider
            .execute(CommandRequest {
                namespace: "seed".to_string(),
                name: "apply".to_string(),
                args: serde_json::json!({
                    "options": {
                        "environment": "production",
                        "profile": "dev"
                    }
                }),
                dry_run: true,
            })
            .await
            .expect_err("seed apply must reject production");
        assert!(
            production
                .to_string()
                .contains("not allowed for production installations")
        );

        let local = provider
            .execute(CommandRequest {
                namespace: "seed".to_string(),
                name: "apply".to_string(),
                args: serde_json::json!({
                    "options": {
                        "environment": "local",
                        "profile": "dev"
                    }
                }),
                dry_run: true,
            })
            .await
            .expect("non-production seed dry run should validate");

        assert_eq!(local.exit_code, 0);
        assert_eq!(local.data["environment"], "local");
        assert_eq!(local.data["profile"], "dev");
    }

    #[tokio::test]
    async fn plan_command_redacts_plaintext_secrets_without_runtime_database() {
        let (receipt_path, receipt_public_key) = write_test_receipt();
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);
        let outcome = provider
            .execute(CommandRequest {
                namespace: "install".to_string(),
                name: "plan".to_string(),
                args: serde_json::json!({
                    "options": {
                        "root": std::env::temp_dir().join(format!("rustok-cli-plan-{}", uuid::Uuid::new_v4())).display().to_string(),
                        "database_url": "postgres://rustok:secret@localhost/rustok",
                        "admin_password": "admin12345",
                        "base_distribution_receipt": receipt_path.display().to_string(),
                        "base_distribution_public_key": receipt_public_key
                    }
                }),
                dry_run: false,
            })
            .await
            .expect("plan command should not require a database runtime");

        std::fs::remove_file(&receipt_path).expect("remove temporary test receipt file");

        assert_eq!(outcome.exit_code, 0);
        assert!(!outcome.data.to_string().contains("admin12345"));
        assert!(!outcome.data.to_string().contains("rustok:secret"));
    }

    #[tokio::test]
    async fn preflight_returns_nonzero_with_redacted_report_when_rollout_is_unavailable() {
        let (receipt_path, receipt_public_key) = write_test_receipt();
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);
        let outcome = provider
            .execute(CommandRequest {
                namespace: "install".into(),
                name: "preflight".into(),
                args: serde_json::json!({
                    "options": {
                        "root": std::env::temp_dir()
                            .join(format!("rustok-cli-preflight-{}", uuid::Uuid::new_v4())),
                        "database_url": "postgres://rustok:db-password@localhost/rustok",
                        "admin_password": "test-admin-password",
                        "base_distribution_receipt": receipt_path,
                        "base_distribution_public_key": receipt_public_key
                    }
                }),
                dry_run: false,
            })
            .await;
        std::fs::remove_file(&receipt_path).expect("remove temporary test receipt file");
        let outcome = outcome.expect("failed preflight should still render a report");
        assert_eq!(outcome.exit_code, 1);
        assert_eq!(outcome.data["passed"], false);
        assert!(
            outcome.data["report"]["issues"]
                .as_array()
                .expect("reported issues")
                .iter()
                .any(|issue| {
                    issue["code"] == rustok_installer::DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE
                })
        );
        let report = outcome.data.to_string();
        assert!(!report.contains("db-password"));
        assert!(!report.contains("test-admin-password"));
    }

    #[tokio::test]
    async fn apply_dry_run_uses_shared_preflight_without_runtime_database() {
        let (receipt_path, receipt_public_key) = write_test_receipt();
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);
        let outcome = provider
            .execute(CommandRequest {
                namespace: "install".to_string(),
                name: "apply".to_string(),
                args: serde_json::json!({
                    "options": {
                        "root": std::env::temp_dir().join(format!("rustok-cli-dry-run-{}", uuid::Uuid::new_v4())).display().to_string(),
                        "database_url": "postgres://rustok:secret@localhost/rustok",
                        "admin_password": "admin12345",
                        "base_distribution_receipt": receipt_path.display().to_string(),
                        "base_distribution_public_key": receipt_public_key
                    }
                }),
                dry_run: true,
            })
            .await
            .expect("apply dry run should not require a database runtime");

        std::fs::remove_file(&receipt_path).expect("remove temporary test receipt file");

        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.data["passed"], serde_json::json!(false));
        assert!(
            outcome.data["report"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["code"] == "distribution_deployment_unavailable")
        );
        assert!(!outcome.data.to_string().contains("admin12345"));
        assert!(!outcome.data.to_string().contains("rustok:secret"));
    }

    #[tokio::test]
    async fn apply_explains_unavailable_rollout_without_reading_the_target() {
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);
        let error = provider
            .execute(CommandRequest {
                namespace: "install".into(),
                name: "apply".into(),
                args: serde_json::json!({}),
                dry_run: false,
            })
            .await
            .expect_err("a real apply has no rollout adapter");
        let message = error.to_string();
        assert!(message.contains(rustok_installer::DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE));
        assert!(message.contains(rustok_installer::DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE));
    }

    #[test]
    fn apply_failure_preserves_recovery_classification_and_redacts_causes() {
        let requested_session_id = Uuid::new_v4();
        let raw_cause = "postgres://user:fixture-db-secret@target/tenant; fixture-admin-secret";
        for (error, code, action, requires_recovery) in [
            (
                rustok_installer::InstallExecutionError::new(raw_cause),
                "installer_execution_refused",
                "review_preflight_and_host_preparation",
                false,
            ),
            (
                rustok_installer::InstallExecutionError::new(raw_cause).mark_recovery_required(),
                "installer_recovery_required",
                "reconcile_target_before_retry",
                true,
            ),
            (
                rustok_installer::InstallExecutionError::requiring_recovery(raw_cause),
                "installer_recovery_required",
                "reconcile_target_before_retry",
                true,
            ),
        ] {
            let outcome = super::render_install_execution_failure(&error, requested_session_id);
            assert_eq!(outcome.exit_code, 1);
            assert_eq!(
                outcome.data,
                serde_json::json!({
                    "code": code,
                    "requested_session_id": requested_session_id,
                    "requires_recovery": requires_recovery,
                    "next_action": action,
                })
            );
            let output = serde_json::to_string(&outcome).unwrap();
            assert!(!output.contains("fixture-db-secret"));
            assert!(!output.contains("fixture-admin-secret"));
            assert!(!output.contains("postgres://"));
            if requires_recovery {
                assert!(outcome.message.contains("before retrying"));
                assert!(outcome.message.contains("Do not assume rollback"));
            } else {
                assert!(outcome.message.contains("Review preflight"));
            }
        }
    }

    #[test]
    fn apply_options_bind_the_requested_session_and_unique_attempt_owner() {
        let requested_session_id = Uuid::new_v4();
        let args = serde_json::json!({"options": {"lock_owner": "operator"}});
        let first = super::parse_apply_options(&args, requested_session_id).unwrap();
        let second = super::parse_apply_options(&args, requested_session_id).unwrap();
        assert_eq!(first.session_id, Some(requested_session_id));
        assert_eq!(second.session_id, Some(requested_session_id));
        let prefix = format!("operator:{requested_session_id}:");
        assert!(first.lock_owner.starts_with(&prefix));
        assert!(second.lock_owner.starts_with(&prefix));
        assert_ne!(first.lock_owner, second.lock_owner);
    }

    #[tokio::test]
    async fn status_refuses_invalid_target_selection_and_distinguishes_unavailable() {
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);
        for args in [
            serde_json::json!({"options": {"session_id": true}}),
            serde_json::json!({"options": {"session_id": ""}}),
            serde_json::json!({"options": {"session_id": "fixture-secret"}}),
            serde_json::json!({"options": {"session_id": Uuid::nil()}}),
            serde_json::json!({"options": {"session": Uuid::new_v4()}}),
            serde_json::json!({"options": {}, "positionals": ["fixture-secret"]}),
        ] {
            let error = provider
                .execute(CommandRequest::new("install", "status", args, false))
                .await
                .unwrap_err();
            assert!(matches!(error, CliCoreError::InvalidInput { .. }));
            assert!(!error.to_string().contains("fixture-secret"));
        }
        let requested = Uuid::new_v4();
        let unavailable = provider
            .execute(CommandRequest::new(
                "install",
                "status",
                serde_json::json!({"options": {"session_id": requested}}),
                false,
            ))
            .await
            .unwrap();
        assert_eq!(unavailable.exit_code, 1);
        assert_eq!(unavailable.data["code"], "installer_status_unavailable");
        assert_eq!(
            unavailable.data["requested_session_id"],
            serde_json::json!(requested)
        );
        assert!(unavailable.data["session_found"].is_null());
        assert!(unavailable.data["receipts"].is_null());
    }

    #[test]
    fn status_receipt_projection_rejects_invalid_owner_evidence() {
        let session_id = Uuid::new_v4();
        let receipt = rustok_installer_persistence::InstallStepReceiptItem {
            id: Uuid::new_v4(),
            session_id,
            attempt_generation: 1,
            step: "preflight".to_owned(),
            outcome: "success".to_owned(),
            input_checksum: "a".repeat(64),
            diagnostics: serde_json::json!({"private": "fixture-secret"}),
            installer_version: "fixture-secret".to_owned(),
            created_at: chrono::Utc::now(),
        };
        let valid = super::project_install_status_receipts(session_id, 1, vec![receipt.clone()])
            .expect("valid receipt must project");
        assert_eq!(valid.len(), 1);
        assert!(
            !serde_json::to_string(&valid)
                .unwrap()
                .contains("fixture-secret")
        );
        for invalid in [
            rustok_installer_persistence::InstallStepReceiptItem {
                session_id: Uuid::new_v4(),
                ..receipt.clone()
            },
            rustok_installer_persistence::InstallStepReceiptItem {
                attempt_generation: 2,
                ..receipt.clone()
            },
            rustok_installer_persistence::InstallStepReceiptItem {
                step: "fixture-secret".to_owned(),
                ..receipt.clone()
            },
            rustok_installer_persistence::InstallStepReceiptItem {
                outcome: "fixture-secret".to_owned(),
                ..receipt.clone()
            },
            rustok_installer_persistence::InstallStepReceiptItem {
                input_checksum: "fixture-secret".to_owned(),
                ..receipt.clone()
            },
        ] {
            assert!(super::project_install_status_receipts(session_id, 1, vec![invalid]).is_none());
        }
    }

    #[tokio::test]
    #[ignore = "requires the fresh dedicated installer status PostgreSQL CI service"]
    async fn status_reads_exact_postgres_session_and_receipt_evidence_without_mutation() {
        use rustok_installer::InstallSchemaPort;
        use rustok_installer_persistence::entities::{install_session, install_step_receipt};
        use sea_orm::{ActiveModelTrait, ConnectionTrait, EntityTrait, Set, Statement};

        const FIXTURE_URL: &str = "postgres://installer_fixture:installer_ci_only@127.0.0.1:5432/rustok_installer_status_fixture";
        let url = std::env::var("RUSTOK_INSTALLER_STATUS_FIXTURE_URL")
            .expect("explicit disposable installer status fixture is required");
        assert!(url == FIXTURE_URL, "refusing a non-fixture database URL");
        let db = sea_orm::Database::connect(&url).await.unwrap();
        let identity = db
            .query_one_raw(Statement::from_string(
                sea_orm::DbBackend::Postgres,
                "SELECT current_database() = 'rustok_installer_status_fixture' AND current_user = 'installer_fixture' AND NOT EXISTS (SELECT 1 FROM information_schema.tables WHERE table_schema = 'public') AS fresh",
            ))
            .await
            .unwrap()
            .unwrap();
        assert!(identity.try_get::<bool>("", "fresh").unwrap());

        let runtime = RuntimeComposition::from_host(
            rustok_runtime::HostRuntimeContext::new(db.clone()),
            serde_json::Value::Null,
        );
        let provider = command_provider(&runtime);
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let absent = Uuid::from_u128(3);
        let status = |id: Option<Uuid>| {
            let args = match id {
                Some(id) => serde_json::json!({"options": {"session_id": id}}),
                None => serde_json::json!({"options": {}}),
            };
            provider.execute(CommandRequest::new("install", "status", args, false))
        };
        let unavailable = status(Some(first)).await.unwrap();
        assert_eq!(unavailable.data["code"], "installer_status_unavailable");
        assert!(unavailable.data["session_found"].is_null());

        super::SeaOrmInstallerPorts
            .apply_owner_schema(&db)
            .await
            .unwrap();
        let empty = status(None).await.unwrap();
        assert_eq!(empty.exit_code, 0);
        assert_eq!(empty.data["initialized"], false);

        let now = chrono::Utc::now();
        for (id, state, created_at) in [
            (first, "recovery_required", now),
            (second, "completed", now + chrono::Duration::seconds(1)),
        ] {
            install_session::ActiveModel {
                id: Set(id),
                tenant_id: Set(None),
                status: Set(state.to_owned()),
                profile: Set("monolith".to_owned()),
                environment: Set("production".to_owned()),
                database_engine: Set("postgres".to_owned()),
                seed_profile: Set("minimal".to_owned()),
                plan_snapshot: Set(serde_json::json!({"private": "fixture-plan-secret"})),
                attempt_generation: Set(1),
                lock_owner: Set(Some("fixture-lock-secret".to_owned())),
                lock_expires_at: Set(Some(now)),
                error_message: Set(Some("fixture-error-secret".to_owned())),
                created_by: Set(None),
                created_at: Set(created_at),
                updated_at: Set(created_at),
                completed_at: Set((state == "completed").then_some(created_at)),
            }
            .insert(&db)
            .await
            .unwrap();

            install_step_receipt::ActiveModel {
                id: Set(Uuid::new_v4()),
                session_id: Set(id),
                attempt_generation: Set(1),
                step: Set("preflight".to_owned()),
                outcome: Set("success".to_owned()),
                input_checksum: Set("a".repeat(64)),
                diagnostics: Set(serde_json::json!({"private": "fixture-receipt-secret"})),
                installer_version: Set("fixture-version-private".to_owned()),
                created_at: Set(created_at),
            }
            .insert(&db)
            .await
            .unwrap();
        }

        let before_sessions = install_session::Entity::find().all(&db).await.unwrap();
        let before_receipts = install_step_receipt::Entity::find().all(&db).await.unwrap();
        let exact = status(Some(first)).await.unwrap();
        assert_eq!(exact.exit_code, 0);
        assert_eq!(exact.data["requested_session_id"], serde_json::json!(first));
        assert_eq!(exact.data["session"]["id"], serde_json::json!(first));
        assert_eq!(exact.data["session"]["status"], "recovery_required");
        assert_eq!(exact.data["session"]["error_recorded"], true);
        assert_eq!(exact.data["session"]["lock_owner_present"], true);
        let receipts = exact.data["receipts"].as_array().unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0]["session_id"], serde_json::json!(first));
        assert_eq!(receipts[0]["step"], "preflight");
        assert_eq!(receipts[0]["outcome"], "success");
        let latest = status(None).await.unwrap();
        assert_eq!(latest.exit_code, 0);
        assert_eq!(latest.data["session"]["id"], serde_json::json!(second));
        assert_eq!(
            latest.data["receipts"][0]["session_id"],
            serde_json::json!(second)
        );
        let missing = status(Some(absent)).await.unwrap();
        assert_eq!(missing.exit_code, 1);
        assert_eq!(missing.data["code"], "installer_session_not_found");
        assert_eq!(missing.data["session_found"], false);
        assert!(missing.data["session"].is_null());
        assert!(missing.data.get("initialized").is_none());

        for output in [exact, latest, missing, unavailable] {
            let text = serde_json::to_string(&output).unwrap();
            for secret in [
                "fixture-plan-secret",
                "fixture-lock-secret",
                "fixture-error-secret",
                "fixture-receipt-secret",
                "fixture-version-private",
            ] {
                assert!(!text.contains(secret));
            }
        }
        let mut after_sessions = install_session::Entity::find().all(&db).await.unwrap();
        let mut before_sessions = before_sessions;
        after_sessions.sort_by_key(|session| session.id);
        before_sessions.sort_by_key(|session| session.id);
        assert_eq!(after_sessions, before_sessions);
        let mut after_receipts = install_step_receipt::Entity::find().all(&db).await.unwrap();
        let mut before_receipts = before_receipts;
        after_receipts.sort_by_key(|receipt| receipt.id);
        before_receipts.sort_by_key(|receipt| receipt.id);
        assert_eq!(after_receipts, before_receipts);
    }

    fn valid_install_args(
        receipt_path: &Path,
        receipt_public_key: &str,
        root: &Path,
    ) -> serde_json::Value {
        serde_json::json!({
            "options": {
                "root": root,
                "database_url": "postgres://rustok:fixture-db-secret@localhost/rustok",
                "admin_password": "fixture-admin-secret",
                "base_distribution_receipt": receipt_path,
                "base_distribution_public_key": receipt_public_key
            },
            "positionals": []
        })
    }

    #[tokio::test]
    async fn plan_preflight_and_apply_dry_run_refuse_ambiguous_inputs_before_target_mutation() {
        let (receipt_path, public_key) = write_test_receipt();
        let root = std::env::temp_dir().join(format!("rustok-invalid-plan-{}", Uuid::new_v4()));
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);
        for (options, expected) in [
            (
                serde_json::json!({"database_secret_ref": "env:DB_SECRET"}),
                "mutually exclusive",
            ),
            (
                serde_json::json!({"admin_password_ref": "env:ADMIN_SECRET"}),
                "mutually exclusive",
            ),
            (
                serde_json::json!({"enable_modules": "never-admitted-owner"}),
                "not in the admitted native build",
            ),
            (
                serde_json::json!({"disable_modules": "auth"}),
                "cannot be disabled",
            ),
            (
                serde_json::json!({"enable_modules": "auth,auth"}),
                "contradictory module selection",
            ),
            (
                serde_json::json!({"enable_modules": "auth", "disable_modules": "auth"}),
                "contradictory module selection",
            ),
            (
                serde_json::json!({"enable_modules": "auth,,cache"}),
                "empty installer module selection item",
            ),
            (serde_json::json!({"enable_module": "auth"}), "unsupported"),
            (
                serde_json::json!({"environment": true}),
                "--environment requires a nonempty value",
            ),
            (
                serde_json::json!({"create_database": "maybe"}),
                "--create-database must be true or false",
            ),
        ] {
            let mut args = valid_install_args(&receipt_path, &public_key, &root);
            args["options"]
                .as_object_mut()
                .unwrap()
                .extend(options.as_object().unwrap().clone());
            for (command, dry_run) in [("plan", false), ("preflight", false), ("apply", true)] {
                let error = provider
                    .execute(CommandRequest::new(
                        "install",
                        command,
                        args.clone(),
                        dry_run,
                    ))
                    .await
                    .expect_err("unsafe or contradictory input must be rejected");
                assert!(matches!(&error, CliCoreError::InvalidInput { .. }));
                let message = error.to_string();
                assert!(message.contains(expected), "{command}: {message}");
                assert!(!message.contains("fixture-db-secret"));
                assert!(!message.contains("fixture-admin-secret"));
                assert!(!root.exists());
            }
        }
        let mut positional = valid_install_args(&receipt_path, &public_key, &root);
        positional["positionals"] = serde_json::json!(["unexpected positional"]);
        for (command, dry_run) in [("plan", false), ("preflight", false), ("apply", true)] {
            let error = provider
                .execute(CommandRequest::new(
                    "install",
                    command,
                    positional.clone(),
                    dry_run,
                ))
                .await
                .expect_err("installer must not silently ignore positional input");
            assert!(
                error
                    .to_string()
                    .contains("does not accept positional arguments")
            );
        }
        assert!(!root.exists());
        std::fs::remove_file(receipt_path).unwrap();
    }

    #[tokio::test]
    async fn plan_checks_receipt_topology_and_dry_run_validates_execution_options() {
        let (receipt_path, public_key) = write_test_receipt();
        let root = std::env::temp_dir().join(format!("rustok-topology-plan-{}", Uuid::new_v4()));
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);
        let mut args = valid_install_args(&receipt_path, &public_key, &root);
        args["options"]["topology"] = serde_json::json!("distributed");
        let error = provider
            .execute(CommandRequest::new("install", "plan", args.clone(), false))
            .await
            .expect_err("monolith receipt cannot validate the distributed plan");
        assert!(
            error
                .to_string()
                .contains("role absent from the admitted distribution bundle")
        );
        let preflight = provider
            .execute(CommandRequest::new("install", "preflight", args, false))
            .await
            .unwrap();
        assert_eq!(preflight.exit_code, 1);
        assert!(
            preflight.data["report"]["issues"]
                .as_array()
                .unwrap()
                .iter()
                .any(|issue| issue["code"] == "invalid_topology")
        );

        let mut args = valid_install_args(&receipt_path, &public_key, &root);
        args["options"]["create_database"] = serde_json::json!("true");
        let parsed = parse_install_plan(&args, None).unwrap();
        assert!(parsed.database.create_if_missing);
        args["options"]["create_database"] = serde_json::json!("false");
        assert!(
            !parse_install_plan(&args, None)
                .unwrap()
                .database
                .create_if_missing
        );

        args["options"]["lock_ttl_secs"] = serde_json::json!("0");
        let error = provider
            .execute(CommandRequest::new("install", "apply", args, true))
            .await
            .expect_err("invalid apply lock TTL cannot pass dry-run");
        assert!(error.to_string().contains("--lock-ttl-secs"));
        assert!(!root.exists());
        std::fs::remove_file(receipt_path).unwrap();
    }

    #[test]
    fn install_demo_intent_is_independent_of_modules() {
        for (options, expected) in [
            (serde_json::json!({}), false),
            (serde_json::json!({"enable_modules":"pages,blog"}), false),
            (serde_json::json!({"import_demo_data":true}), true),
            (
                serde_json::json!({"import_demo_data":false,"enable_modules":"pages"}),
                false,
            ),
        ] {
            let (profile, demo) = parse_install_seed_intent(&options).unwrap();
            assert_eq!(profile, SeedProfile::Minimal);
            assert_eq!(demo, expected);
        }
        assert_eq!(
            parse_install_seed_intent(
                &serde_json::json!({"seed_profile":"minimal","import_demo_data":true})
            )
            .unwrap(),
            (SeedProfile::Minimal, true)
        );
        assert_eq!(
            parse_install_seed_intent(&serde_json::json!({"seed_profile":"dev"})).unwrap(),
            (SeedProfile::Dev, false)
        );
        assert!(
            parse_install_seed_intent(
                &serde_json::json!({"import_demo_data": false, "seed_profile":"dev"})
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn demo_seed_selects_default_starter_only_in_demo_dev_profile() {
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);
        for (environment, profile, requested, expected) in [
            ("demo", "dev", None, Some("default")),
            ("local", "dev", None, None),
            ("test", "dev", None, None),
            ("demo", "minimal", None, None),
            ("demo", "dev", Some("none"), None),
            ("local", "dev", Some("default"), Some("default")),
        ] {
            let outcome = provider.execute(CommandRequest {
                namespace: "seed".into(),
                name: "apply".into(),
                args: serde_json::json!({"options": {"environment": environment, "profile": profile, "starter": requested}}),
                dry_run: true,
            }).await.expect("seed dry-run without database");
            assert_eq!(outcome.data["starter"].as_str(), expected);
        }
    }

    #[tokio::test]
    async fn starter_import_dry_run_validates_default_blueprint_without_runtime_database() {
        let runtime = RuntimeComposition::without_database(serde_json::Value::Null);
        let provider = command_provider(&runtime);
        let outcome = provider
            .execute(CommandRequest {
                namespace: "starter".to_string(),
                name: "import".to_string(),
                args: serde_json::json!({
                    "options": {
                        "tenant_slug": "demo",
                        "starter": "default"
                    }
                }),
                dry_run: true,
            })
            .await
            .expect("starter import dry run should not require a database runtime");

        assert_eq!(outcome.exit_code, 0);
        assert_eq!(outcome.data["blueprint_id"], "default-starter");
        assert_eq!(outcome.data["dry_run"], true);
    }
}

#[cfg(test)]
mod contract_tests;
