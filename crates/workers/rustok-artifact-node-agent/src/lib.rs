//! Independent node-local materialization and readiness agent for dynamic
//! RusToK module artifacts.
//!
//! This crate receives only owner-issued assignments through the mTLS node
//! controller. It reads durable artifact CAS directly, uses the canonical
//! instance layout for local cache files, and checks the exact sandbox runtime
//! required by the assigned payload. It has no database, topology, policy,
//! product, AI, Alloy, or application-server dependency.

mod agent;
mod config;
mod materializer;
mod native_lease;
mod native_preparer;
#[cfg(any(target_os = "linux", windows))]
mod native_process;
#[cfg(any(target_os = "linux", windows))]
mod native_readiness;
pub mod slot_supervisor;
pub mod watchdog;

pub use agent::{
    ArtifactNodeAgent, ArtifactNodeAgentError, ArtifactNodeAssignmentController,
    ArtifactNodeMaterializationError, ArtifactNodeMaterializer, NodeArtifactPreparation,
};
pub use config::{ArtifactNodeAgentConfig, NativeRolePreparerConfig};
pub use materializer::StorageArtifactNodeMaterializer;
pub use native_preparer::NativeRolePreparer;
#[cfg(any(target_os = "linux", windows))]
pub use native_readiness::{
    ManagedFirstInstall, ManagedFirstInstallTermination, ManagedNativeDrain, ManagedNativeExit,
    ManagedSuccessorBoot, NativeCandidatePreflight, NativeCandidateStatus,
    NativeDrainRecordContext, NativeDrainReporter, NativeIngressExchange, NativePlannedDrain,
    NativeReadinessObserver, NativeRecoveryDrainClient, NativeRecoveryDrainPlan,
    NativeRecoveryExit, NativeRecoveryIngress, NativeServingHandoff, NativeServingObservation,
    NativeServingStatus, NativeSuccessorBootConfig, NativeSuccessorIngress, NativeSuccessorLaunch,
    PlannedDrainOutcome,
};
pub use slot_supervisor::{
    DeploymentSlot, FencedWorkerGenerationCoordinator, HttpSsrSwitchingCoordinator,
    PostSwitchRecoveryReceipt, PreSwitchFailureReceipt, SlotState, SlotSupervisor,
    SlotSupervisorError, TrafficSwitchReceipt, WorkerFenceReceipt, WorkerHandoffReceipt,
    WorkerRollbackReceipt,
};
pub use watchdog::{NodeWatchdog, WatchdogConfig, WatchdogRecoveryReceipt, WatchdogStatus};

#[cfg(test)]
mod contract_tests;
