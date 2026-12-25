//! # rustok-installer
//!
//! Shared installer foundation contracts for RusToK.
//!
//! The crate intentionally contains no HTTP, CLI, or database adapter code.
//! Those layers should call these typed contracts instead of reimplementing
//! install state, checksum, secret-redaction, and preflight policy rules.

#[cfg(feature = "host-runtime")]
mod deployment;
#[cfg(feature = "host-runtime")]
mod execution;
mod plan;
mod preflight;
mod receipt;
mod secrets;
#[cfg(feature = "seed-runtime")]
mod seed;
mod state;

#[cfg(feature = "host-runtime")]
pub use deployment::{
    DistributionDeploymentOutput, InstallDeploymentPort, InstallDistributionDeployment,
    InstallDistributionDeploymentReceipt, InstallDistributionDeploymentRequest,
    InstallDistributionPreparation, InstallDistributionPreparationRequest,
    InstallRoleDeploymentObservation, distribution_deployment_request,
    execute_distribution_deployment,
};
#[cfg(feature = "host-runtime")]
pub use execution::execute_install_apply;
#[cfg(feature = "host-runtime")]
pub use execution::{
    DEFAULT_INSTALL_LOCK_TTL_SECS, InstallAdminOutcome, InstallAdminPort, InstallApplyOptions,
    InstallApplyOutput, InstallBootstrapPort, InstallDatabasePort, InstallDatabaseReady,
    InstallDemoOutcome, InstallDemoPort, InstallExecutionError, InstallExecutor,
    InstallPersistencePort, InstallReceiptRecord, InstallSchemaPort, InstallSeedOutcome,
    InstallSeedPort, InstallSessionRecord, InstallVerificationOutcome, InstallVerificationPort,
    MAX_INSTALL_LOCK_TTL_SECS, build_install_lock_owner, is_valid_install_lock_ttl_secs,
};
pub use plan::{
    AdminBootstrap, DatabaseConfig, DatabaseEngine, InstallComposition, InstallDistributionBinding,
    InstallEnvironment, InstallEventDelivery, InstallPlan, InstallProfile, InstallRole,
    InstallRoleAssignment, InstallSurface, InstallTopology, InstallTopologyMode, ModuleSelection,
    SeedProfile, TenantBootstrap,
};
#[cfg(not(feature = "host-runtime"))]
pub use plan::{InstallDistributionRole, InstallDistributionRoleArtifact};
pub use preflight::{
    DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_CODE, DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE,
    EVENT_DELIVERY_UNAVAILABLE_CODE, EVENT_DELIVERY_UNAVAILABLE_MESSAGE, PreflightIssue,
    PreflightReport, PreflightSeverity, evaluate_preflight, evaluate_preflight_with_deployment,
    evaluate_preflight_with_host_capabilities,
};
#[cfg(feature = "host-runtime")]
pub use receipt::VerifiedInstallBaseDistributionReceipt;
#[cfg(feature = "host-runtime")]
pub use receipt::load_base_distribution_receipt;
pub use receipt::{InstallReceipt, ReceiptError, ReceiptOutcome, checksum_json};
#[cfg(feature = "host-runtime")]
pub use rustok_runtime::{
    INSTANCE_LAYOUT_REVISION, InstanceLayout, InstanceLayoutError, InstanceLayoutMarker,
    InstanceLayoutPreparation, InstancePlacement,
};
#[cfg(feature = "host-runtime")]
pub use rustok_runtime::{bind_instance_placement, prepare_instance_layout};

#[cfg(not(feature = "host-runtime"))]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct InstancePlacement {
    pub instance_id: uuid::Uuid,
    pub root: String,
}

#[cfg(not(feature = "host-runtime"))]
impl InstancePlacement {
    pub fn new(root: impl Into<String>) -> Self {
        Self {
            instance_id: uuid::Uuid::new_v4(),
            root: root.into(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.instance_id.is_nil() {
            return Err("instance ID must not be nil".to_owned());
        }
        if self.root.trim().is_empty() {
            return Err("instance root is required".to_string());
        }
        if self.root.contains('\0') {
            return Err("instance root contains a NUL character".to_string());
        }
        Ok(())
    }
}

pub use secrets::{
    SecretMode, SecretRef, SecretResolutionError, SecretValue, redact_install_plan, redact_secret,
    resolve_local_secret_value,
};
#[cfg(feature = "seed-runtime")]
pub use seed::{
    SeedContentError, SeedContentOutcome, SeedContentPort, SeedContentRequest, SeedExecutionError,
    SeedExecutionOutcome, SeedExecutionRequest, SeedModulePort, SeedPrincipalPort, SeedTenant,
    SeedTenantPort, SeedTenantRequest, SeedUser, SeedUserRequest, execute_seed_profile,
};
pub use state::{InstallState, InstallStep, ParseInstallStateError, StateTransitionError};

#[cfg(all(test, not(feature = "host-runtime")))]
mod non_host_placement_tests {
    use super::InstancePlacement;

    #[test]
    fn non_host_placement_rejects_nil_instance_id() {
        let mut placement = InstancePlacement::new("instance");
        assert!(placement.validate().is_ok());
        placement.instance_id = uuid::Uuid::nil();
        assert!(placement.validate().is_err());
    }
}

#[cfg(test)]
mod contract_tests;
