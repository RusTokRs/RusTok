//! # rustok-installer-persistence
//!
//! SeaORM persistence adapter for durable installer state. It owns database
//! readiness, schema application, durable sessions, step receipts, and the
//! reusable installer ports shared by the HTTP and CLI wrappers.

mod distribution_observation;
pub mod entities;
mod persistence;
mod prepared_core;
mod seaorm_ports;

pub use distribution_observation::{
    InstallerDeployment, InstallerOperationsTools, bind_install_rollout_command,
    observe_install_distribution_deployment,
    submit_install_distribution_rollout,
};
pub use entities::install_http_job::Model as InstallHttpJobModel;
pub use persistence::{
    HTTP_INSTALL_JOB_RECOVERY_REQUIRED_MESSAGE, InstallStepReceiptItem, InstallerPersistenceService,
};
pub use prepared_core::{
    CORE_INSTALL_PREPARATION_CONTRACT, CoreInstallPreparation, CoreInstallPreparationPayload,
    CoreInstallTarget, CoreUpdateLaunch, CoreUpdateLaunchPayload, CoreUpdateLaunchTrust,
    PreparedCoreFiles, CORE_UPDATE_LAUNCH_CONTRACT,
};
pub use seaorm_ports::{
    SeaOrmInstallerApplyPorts, SeaOrmInstallerBootstrapPorts, SeaOrmInstallerPorts,
    verify_installer_identity,
};

#[cfg(test)]
mod contract_tests;
