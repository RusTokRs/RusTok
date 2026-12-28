//! # rustok-installer-persistence
//!
//! SeaORM persistence adapter for durable installer state. It owns database
//! readiness, schema application, durable sessions, step receipts, and the
//! reusable installer ports shared by the HTTP and CLI wrappers.

mod backup_target;
mod distribution_observation;
pub mod entities;
mod persistence;
mod prepared_core;
mod prepared_update;
mod recovery_cutover;
mod seaorm_ports;
mod update_activation;
mod update_ingress;
mod update_launch;
mod update_maintenance;
mod update_serving;
mod update_traffic;
mod update_workers;

pub use backup_target::{
    BackupCompositionObservation, BackupTargetHistoryInput, BackupTargetReview,
    backup_target_inventory_sha256, inspect_backup_target, observe_backup_composition,
};
pub use distribution_observation::{
    InstallerDeployment, InstallerOperationsTools, bind_install_rollout_command,
    observe_install_distribution_deployment, submit_install_distribution_rollout,
};
pub use entities::install_http_job::Model as InstallHttpJobModel;
pub use persistence::{
    HTTP_INSTALL_JOB_RECOVERY_REQUIRED_MESSAGE, InstallStepReceiptItem, InstallerPersistenceService,
};
pub use prepared_core::{
    CORE_INSTALL_PREPARATION_CONTRACT, CORE_RECOVERY_LAUNCH_CONTRACT, CORE_UPDATE_LAUNCH_CONTRACT,
    CoreInstallPreparation, CoreInstallPreparationPayload, CoreInstallTarget, CoreUpdateLaunch,
    CoreUpdateLaunchPayload, CoreUpdateLaunchTrust, PreparedCoreFiles,
};
pub use prepared_update::{
    CORE_UPDATE_PREPARATION_CONTRACT, CoreUpdateDrainPlan, CoreUpdateHost, CoreUpdatePreparation,
    CoreUpdatePreparationPayload,
};
pub use seaorm_ports::{
    InstallerStaticModuleSettings, SeaOrmInstallerApplyPorts, SeaOrmInstallerBootstrapPorts,
    SeaOrmInstallerPorts, verify_installer_admin, verify_installer_identity,
};

pub use recovery_cutover::{
    CORE_RECOVERY_CUTOVER_CONTRACT, CoreRecoveryCutover, CoreRecoveryCutoverCheck,
    CoreRecoveryCutoverPayload, inspect_core_recovery_cutover,
};
pub use update_launch::{
    CoreUpdateLaunchPlanView, authorize_core_recovery_launch_file,
    authorize_core_update_launch_file,
};
pub use update_maintenance::{
    CORE_RECOVERY_MAINTENANCE_CONTRACT, CORE_RECOVERY_TARGET_REHEARSAL_CONTRACT,
    CORE_UPDATE_MAINTENANCE_CONTRACT, CORE_UPDATE_ROLLBACK_REHEARSAL_CONTRACT,
    CoreRecoveryDrainTarget, CoreUpdateMaintenance, CoreUpdateMaintenancePayload,
    CoreUpdateMaintenanceReceipt, CoreUpdateRollbackRehearsal, CoreUpdateRollbackRehearsalOutcome,
    CoreUpdateRollbackRehearsalPayload,
};
pub use update_workers::{
    CORE_RECOVERY_WORKERS_CONTRACT, CORE_UPDATE_WORKERS_CONTRACT, CoreUpdateWorkerPlanView,
    CoreUpdateWorkers, CoreUpdateWorkersPayload,
};

pub use update_traffic::{
    CORE_RECOVERY_TRAFFIC_CONTRACT, CORE_UPDATE_TRAFFIC_CONTRACT, CoreUpdateTraffic,
    CoreUpdateTrafficHost, CoreUpdateTrafficPayload, CoreUpdateTrafficPlanView,
};

pub use update_ingress::{
    CORE_RECOVERY_INGRESS_CONTRACT, CORE_UPDATE_INGRESS_CONTRACT, CoreUpdateIngress,
    CoreUpdateIngressPayload, CoreUpdateIngressPlanView, inspect_core_recovery_ingress,
    inspect_core_update_ingress,
};

pub use update_activation::{
    CORE_RECOVERY_ACTIVATION_CONTRACT, CORE_UPDATE_ACTIVATION_CONTRACT, CoreUpdateActivation,
    CoreUpdateActivationPayload, inspect_core_recovery_activation, inspect_core_update_activation,
};
pub use update_serving::{
    CORE_RECOVERY_SERVING_CONTRACT, CORE_UPDATE_SERVING_CONTRACT, CoreRecoveryServing,
    CoreRecoveryServingPayload, CoreUpdateServing, CoreUpdateServingPayload,
    inspect_core_update_serving,
};

#[cfg(test)]
mod contract_tests;
