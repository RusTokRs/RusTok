//! Durable desired/observed reconciliation for verified native distributions.
//!
//! The control plane records exact topology and node evidence. Deployment
//! agents perform the actual binary rollout outside this crate.

mod agent;
mod native_activation;
mod native_drain;
mod native_ingress;
mod native_launch;
mod native_traffic;
mod native_workers;
mod recovery_cutover;
pub use native_activation::{
    ModuleStaticNativeActivationCommand, ModuleStaticNativeActivationPlan,
    ModuleStaticNativeActivationReceipt,
};
pub use recovery_cutover::{
    ModuleStaticNativeRecoveryCutoverPlan, inspect_native_recovery_cutover,
};
mod native_serving;
pub use agent::{ModuleStaticDistributionAgentPort, SeaOrmModuleStaticDistributionAgentService};
pub use native_drain::{
    ModuleStaticNativeDrainAuthorizationCommand, ModuleStaticNativeDrainClaimCommand,
    ModuleStaticNativeDrainPlan, ModuleStaticNativeDrainWorkItem,
    ModuleStaticNativePredecessorDrainCommand, ModuleStaticNativePredecessorDrainReceipt,
    ModuleStaticNativeRecoveryDrainWorkItem, ModuleStaticNativeRecoveryExit,
};
pub use native_ingress::{
    ModuleStaticNativeIngressAuthorizationCommand, ModuleStaticNativeIngressClaimCommand,
    ModuleStaticNativeIngressHandoff, ModuleStaticNativeIngressObservation,
    ModuleStaticNativeIngressObservationCommand, ModuleStaticNativeIngressObservationReceipt,
    ModuleStaticNativeIngressPlan, ModuleStaticNativeIngressRequest,
    ModuleStaticNativeIngressWorkItem,
};
pub use native_launch::{
    ModuleStaticNativeLaunchAuthorizationCommand, ModuleStaticNativeLaunchBootCommand,
    ModuleStaticNativeLaunchBootReceipt, ModuleStaticNativeLaunchClaimCommand,
    ModuleStaticNativeLaunchPlan, ModuleStaticNativeLaunchWorkItem, record_native_launch_boot,
    record_native_recovery_launch_boot,
};
pub use native_serving::{
    ModuleStaticNativeServingAuthorizationCommand, ModuleStaticNativeServingHandoff,
    ModuleStaticNativeServingLease, ModuleStaticNativeServingPlan,
    ModuleStaticNativeServingReadCommand, ModuleStaticNativeServingRenewCommand,
    confirm_native_recovery_serving_continuity, confirm_native_serving_continuity,
    verify_native_recovery_serving_lease, verify_native_serving_lease,
};
pub use native_traffic::{
    ModuleStaticNativeReadinessObservation, ModuleStaticNativeReadinessStatus,
    ModuleStaticNativeTrafficAuthorizationCommand, ModuleStaticNativeTrafficCommand,
    ModuleStaticNativeTrafficHandoff, ModuleStaticNativeTrafficPlan,
    ModuleStaticNativeTrafficWindow, consume_native_recovery_traffic, consume_native_traffic,
    revalidate_native_recovery_traffic, revalidate_native_traffic,
};
pub use native_workers::{
    ModuleStaticNativeWorkerAuthorizationCommand, ModuleStaticNativeWorkerConsumeCommand,
    ModuleStaticNativeWorkerPlan, consume_native_recovery_worker_admission,
    consume_native_worker_admission,
};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, QueryResult, Statement};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::backend::SupportedBackend;
use crate::{
    ControlPlaneInfrastructure, ModuleCommandContext, ModuleStaticDistributionExecutorMode,
    ModuleStaticDistributionRelease, ModuleStaticDistributionReleaseState,
    ModuleStaticDistributionReleaseStatus, ModuleStaticDistributionRole,
    data::uuid_from_row,
    distribution_release::{commit_recovery_release, load_release_record, load_release_state},
    installation::valid_digest,
    promotion::{digest_json, valid_reference},
    reconciliation::{
        ModuleDesiredObservedState, ModuleReconciliationEvidence, ModuleReconciliationFailure,
        ModuleReconciliationPhase,
    },
};

const ROLLOUT_STATE_ID: &str = "current";
const TOPOLOGY_DIGEST_CONTRACT: &str = "rustok.static_distribution.topology";
const MAX_TARGET_ASSIGNMENTS: usize = 1024;
const MAX_NODE_ID_BYTES: usize = 128;
const MAX_REFERENCE_BYTES: usize = 512;
const MAX_POLICY_REVISION_BYTES: usize = 128;
const MAX_FAILURE_CODE_BYTES: usize = 128;
const MAX_FAILURE_DETAIL_BYTES: usize = 2_000;
const MAX_AGENT_ID_BYTES: usize = 128;
const ASSIGNMENT_LEASE_SECONDS: i64 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStaticDistributionRolloutStatus {
    Preparing,
    Activating,
    Converged,
    Failed,
    Degraded,
    Superseded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStaticDistributionTransitionKind {
    Update,
    Recovery,
}

impl ModuleStaticDistributionTransitionKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Update => "update",
            Self::Recovery => "recovery",
        }
    }

    fn parse(value: &str) -> Result<Self, ModuleStaticDistributionRolloutError> {
        match value {
            "update" => Ok(Self::Update),
            "recovery" => Ok(Self::Recovery),
            _ => Err(ModuleStaticDistributionRolloutError::Store(
                "static distribution transition kind is invalid".to_string(),
            )),
        }
    }
}

impl ModuleStaticDistributionRolloutStatus {
    /// Whether node agents may still claim assignments from this rollout.
    ///
    /// Claimability deliberately extends past convergence: a converged
    /// rollout remains the desired state and agents must be able to claim
    /// its active assignments to report post-convergence drift, and a
    /// degraded rollout must let the failed assignment be re-prepared
    /// under a fresh lease so it can converge again.
    const fn is_claimable(self) -> bool {
        matches!(
            self,
            Self::Preparing | Self::Activating | Self::Converged | Self::Degraded
        )
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Activating => "activating",
            Self::Converged => "converged",
            Self::Failed => "failed",
            Self::Degraded => "degraded",
            Self::Superseded => "superseded",
        }
    }

    fn parse(value: &str) -> Result<Self, ModuleStaticDistributionRolloutError> {
        match value {
            "preparing" => Ok(Self::Preparing),
            "activating" => Ok(Self::Activating),
            "converged" => Ok(Self::Converged),
            "failed" => Ok(Self::Failed),
            "degraded" => Ok(Self::Degraded),
            "superseded" => Ok(Self::Superseded),
            _ => Err(ModuleStaticDistributionRolloutError::Store(
                "static distribution rollout status is invalid".to_string(),
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionTopologySnapshot {
    pub topology_reference: String,
    pub topology_digest: String,
    pub assignments: Vec<ModuleStaticDistributionAssignment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionAssignment {
    pub node_id: String,
    pub role: ModuleStaticDistributionRole,
    pub candidate_artifact_digest: String,
}

/// Failure of a [`ModuleStaticDistributionTopologyResolver`] port.
#[derive(Debug, Error)]
pub enum ModuleStaticDistributionTopologyResolveError {
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Store(String),
}

#[async_trait]
pub trait ModuleStaticDistributionTopologyResolver: Send + Sync {
    async fn resolve(
        &self,
        release: &ModuleStaticDistributionRelease,
        policy_revision: &str,
    ) -> Result<
        ModuleStaticDistributionTopologySnapshot,
        ModuleStaticDistributionTopologyResolveError,
    >;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionRolloutRequest {
    pub distribution_release_id: Uuid,
    pub expected_release_state_revision: u64,
    pub expected_distribution_release_revision: u64,
    pub expected_rollout_state_revision: u64,
    pub policy_revision: String,
    /// Hash of exact verified staging and recovery evidence for installer
    /// handoffs. Absent on ordinary rollout requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installer_preparation_digest: Option<String>,
    pub context: ModuleCommandContext,
}

/// A signed adapter binds a staging operation to one still-serving local
/// predecessor. This is not a maintenance, launch, migration or traffic permit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModuleStaticNativeUpdateStage {
    pub predecessor_rollout_id: Uuid,
    pub node_id: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionRecoveryRequest {
    pub current_rollout_id: Uuid,
    pub expected_release_state_revision: u64,
    pub expected_rollout_state_revision: u64,
    pub policy_revision: String,
    pub reason: String,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionAssignmentReport {
    pub claim_id: Uuid,
    pub rollout_id: Uuid,
    pub node_id: String,
    pub role: ModuleStaticDistributionRole,
    pub candidate_artifact_digest: String,
    pub expected_observation_revision: u64,
    pub phase: ModuleReconciliationPhase,
    pub distribution_release_id: Uuid,
    pub distribution_release_revision: u64,
    pub composition_revision: u64,
    pub composition_digest: String,
    pub bundle_root_digest: String,
    pub role_set_digest: String,
    pub policy_revision: String,
    pub executor_mode: ModuleStaticDistributionExecutorMode,
    pub health_evidence: Option<ModuleReconciliationEvidence>,
    pub failure: Option<ModuleReconciliationFailure>,
    pub agent_id: String,
    pub idempotency_key: Uuid,
}

/// Authenticated pull request from a node agent. The agent can claim only an
/// owner-selected assignment for its own node; it never receives a generic
/// command or chooses a release, role, or artifact identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionAssignmentClaimCommand {
    pub node_id: String,
    pub agent_id: String,
}

/// Extends one exact assignment lease while bounded materialization or a
/// process/health transition is still in progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionAssignmentHeartbeatCommand {
    pub claim_id: Uuid,
    pub agent_id: String,
}

/// Immutable work handed to an authenticated outside-candidate node agent.
/// It is valid only while `lease_expires_at` remains current in the owner
/// ledger. The agent reports through the same claim and cannot mutate any
/// other assignment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionAssignmentWorkItem {
    pub claim_id: Uuid,
    pub lease_expires_at: DateTime<Utc>,
    pub expected_observation_revision: u64,
    pub rollout: ModuleStaticDistributionRolloutWorkIdentity,
    pub assignment: ModuleStaticDistributionRolloutAssignment,
}

/// The minimum rollout identity needed by one node agent. It deliberately
/// excludes assignments and observations for other nodes and roles.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionRolloutWorkIdentity {
    pub rollout_id: Uuid,
    /// Exact owner-recorded predecessor, not inferred from artifact bytes.
    pub predecessor_rollout_id: Option<Uuid>,
    pub rollout_revision: u64,
    /// Aggregate phase under the owner lock when this claim was issued.
    /// A healthy assignment is not granted traffic until Activating.
    pub status: ModuleStaticDistributionRolloutStatus,
    pub distribution_release_id: Uuid,
    pub distribution_release_revision: u64,
    pub composition_revision: u64,
    pub composition_digest: String,
    pub bundle_reference: String,
    pub bundle_root_digest: String,
    pub role_set_digest: String,
    pub policy_revision: String,
    pub executor_mode: ModuleStaticDistributionExecutorMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleStaticDistributionAssignmentHeartbeatReceipt {
    pub claim_id: Uuid,
    pub lease_expires_at: DateTime<Utc>,
    /// Owner database clock sampled after renewal while the row is locked.
    pub lease_checked_at: DateTime<Utc>,
}

impl ModuleStaticDistributionAssignmentHeartbeatReceipt {
    /// Remaining lease by the owner's clock, independent of the node's wall clock.
    pub fn remaining_window(&self) -> Option<std::time::Duration> {
        let remaining = (self.lease_expires_at - self.lease_checked_at)
            .to_std()
            .ok()?;
        (!remaining.is_zero()
            && remaining <= std::time::Duration::from_secs(ASSIGNMENT_LEASE_SECONDS as u64))
        .then_some(remaining)
    }
}

/// Request/staging, recovery and assignment authorizers run on the owner's
/// transaction before owner locks and again before successful commit
/// (including replay). The
/// second call must only revalidate already acquired authority and its
/// deadline; implementations must not perform unbounded external I/O or
/// acquire new locks out of order. Node agent transport authentication
/// remains an independent host responsibility.
#[async_trait]
pub trait ModuleStaticDistributionRolloutAuthorizer: Send + Sync {
    /// Staging an update requires its own authority; first-install, ordinary
    /// deployment and maintenance approvals are not interchangeable.
    async fn authorize_native_update_stage(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _command: &ModuleStaticDistributionRolloutRequest,
        _stage: &ModuleStaticNativeUpdateStage,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native update staging requires a separate operator decision".into(),
        ))
    }

    /// Authenticate the operator and validate independently persisted
    /// maintenance evidence for the exact plan digest on this transaction.
    /// Called before owner locks and again before commit; the recheck must
    /// not acquire new authority locks or invoke unbounded external I/O.
    /// Byte preparation, a deployment principal, or a caller's assertion
    /// is not maintenance authorization. Acquire host authority locks here,
    /// before the owner takes the security epoch and rollout locks.
    async fn authorize_native_drain_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeDrainAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native predecessor stop requires an authorized maintenance operation".into(),
        ))
    }

    /// Authenticate a separate decision to stop the active native process for
    /// the exact retained rollback target. An update approval is not a rollback
    /// approval; verify the retained target's rehearsal against the live schema.
    async fn authorize_native_recovery_drain_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeDrainAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native recovery stop requires independently verified rollback evidence".into(),
        ))
    }

    /// Verify the independently signed, current launch evidence and the
    /// authenticated operator in the same transaction before owner locks.
    /// A stop receipt or signed first-install preparation is not evidence.
    async fn authorize_native_launch_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeLaunchAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native successor launch requires separately verified execution evidence".into(),
        ))
    }

    /// Separate default-deny authority. Update approval cannot launch Recovery.
    async fn authorize_native_recovery_launch_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeLaunchAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery launch requires separately verified execution evidence".into(),
        ))
    }

    /// Independently verify the worker-start approval and authenticated operator.
    /// Launch evidence and the boot receipt alone do not authorize worker startup.
    /// Called before owner locks and again at settlement in the same transaction.
    async fn authorize_native_worker_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeWorkerAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native workers require separate operator approval".into(),
        ))
    }

    /// An Update worker decision cannot authorize the retained Recovery process.
    async fn authorize_native_recovery_worker_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeWorkerAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery workers require separate operator approval".into(),
        ))
    }

    /// Verify the authenticated traffic operator and independently attested
    /// exact listener/readiness observation, not just its supplied status.
    /// Called before owner locks and again at settlement in the same transaction.
    async fn authorize_native_traffic_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeTrafficAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native traffic requires separate operator approval and attested readiness".into(),
        ))
    }

    /// Default-deny authority for a separate, fully healthy Recovery window.
    async fn authorize_native_recovery_traffic_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeTrafficAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery traffic requires an independent operator approval".into(),
        ))
    }

    /// Verify an independently authorized publication and exact nominated
    /// listener address. Local business-route consent is not publication consent.
    /// Called before owner locks and again at settlement in the same transaction.
    async fn authorize_native_ingress_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeIngressAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native ingress requires a separate publication decision".into(),
        ))
    }

    /// Update publication approval cannot authorize Recovery.
    async fn authorize_native_recovery_ingress_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeIngressAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery ingress requires independent publication approval".into(),
        ))
    }

    /// A temporary ingress observation is not sustained serving authority.
    /// Called before owner locks and again before committing the exact lease.
    async fn authorize_native_serving_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeServingAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native serving requires an independent operator decision".into(),
        ))
    }

    /// Independent Recovery serving decision over the exact reviewed cutover
    /// plan and renewable horizon. Update serving authority and the read-only
    /// Recovery cutover check do not authorize this write.
    async fn authorize_native_recovery_serving_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeServingAuthorizationCommand,
        _expected_cutover_plan_digest: &str,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery serving requires a separate operator decision".into(),
        ))
    }

    /// Neither a serving key nor a fresh health probe implies activation.
    /// Rechecked in the same transaction after the activation and outbox writes.
    async fn authorize_native_activation_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeActivationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native activation requires separate operator approval".into(),
        ))
    }

    /// Recovery activation is a separate signed decision over the retained
    /// process's renewed serving generation, never an Update approval.
    async fn authorize_native_recovery_activation_intent(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleStaticNativeActivationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery activation requires separate operator approval".into(),
        ))
    }

    async fn authorize_request(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        command: &ModuleStaticDistributionRolloutRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError>;

    async fn authorize_report(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        command: &ModuleStaticDistributionAssignmentReport,
    ) -> Result<(), ModuleStaticDistributionRolloutError>;

    async fn authorize_assignment_claim(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        command: &ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError>;

    async fn authorize_assignment_heartbeat(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        command: &ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError>;

    async fn authorize_recovery(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        command: &ModuleStaticDistributionRecoveryRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError>;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionRolloutAssignment {
    pub node_id: String,
    pub role: ModuleStaticDistributionRole,
    pub candidate_artifact_digest: String,
    pub predecessor_artifact_digest: Option<String>,
    pub ordinal: u16,
    pub observation_revision: u64,
    pub phase: ModuleReconciliationPhase,
    pub health_evidence: Option<ModuleReconciliationEvidence>,
    pub failure: Option<ModuleReconciliationFailure>,
    pub reported_by: Option<String>,
    pub last_report_digest: Option<String>,
    pub active_claim_id: Option<Uuid>,
    pub claimed_by_agent: Option<String>,
    pub claim_expires_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionRollout {
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Option<Uuid>,
    pub distribution_release_id: Uuid,
    pub transition_kind: ModuleStaticDistributionTransitionKind,
    pub rollout_revision: u64,
    pub distribution_release_revision: u64,
    pub release_state_revision_at_request: u64,
    pub composition_revision: u64,
    pub composition_digest: String,
    pub bundle_reference: String,
    pub bundle_root_digest: String,
    pub role_set_digest: String,
    pub executor_mode: ModuleStaticDistributionExecutorMode,
    pub topology_reference: String,
    pub topology_digest: String,
    pub policy_revision: String,
    pub target_assignment_count: u16,
    pub status: ModuleStaticDistributionRolloutStatus,
    pub requested_by: Uuid,
    pub failure: Option<ModuleReconciliationFailure>,
    pub assignments: Vec<ModuleStaticDistributionRolloutAssignment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionRolloutReceipt {
    pub rollout_id: Uuid,
    pub rollout_revision: u64,
    pub rollout_state_revision: u64,
    pub status: ModuleStaticDistributionRolloutStatus,
    pub created: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStaticDistributionAssignmentReportReceipt {
    pub rollout_id: Uuid,
    pub rollout_revision: u64,
    pub rollout_state_revision: u64,
    pub rollout_status: ModuleStaticDistributionRolloutStatus,
    pub node_id: String,
    pub role: ModuleStaticDistributionRole,
    pub observation_revision: u64,
    pub phase: ModuleReconciliationPhase,
    pub created: bool,
}

#[derive(Clone)]
pub struct SeaOrmModuleStaticDistributionRolloutService<A, T> {
    db: DatabaseConnection,
    authorizer: A,
    topology: T,
    infrastructure: ControlPlaneInfrastructure,
}

impl<A, T> SeaOrmModuleStaticDistributionRolloutService<A, T> {
    pub(crate) fn with_infrastructure(
        db: DatabaseConnection,
        authorizer: A,
        topology: T,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            authorizer,
            topology,
            infrastructure,
        }
    }
}

impl<A, T> SeaOrmModuleStaticDistributionRolloutService<A, T>
where
    A: ModuleStaticDistributionRolloutAuthorizer,
    T: ModuleStaticDistributionTopologyResolver,
{
    /// Submit an installer operation only against this same owner's
    /// admitted bundle. Both the bundle lookup and the request use this
    /// service's database; request admission also fences release revisions.
    pub async fn request_install_bound(
        &self,
        command: ModuleStaticDistributionRolloutRequest,
        binding: &crate::ModuleStaticDistributionInstallBinding,
    ) -> Result<ModuleStaticDistributionRolloutReceipt, ModuleStaticDistributionRolloutError> {
        self.request_with_install_binding(command, Some(binding), None)
            .await
    }

    pub async fn request(
        &self,
        command: ModuleStaticDistributionRolloutRequest,
    ) -> Result<ModuleStaticDistributionRolloutReceipt, ModuleStaticDistributionRolloutError> {
        self.request_with_install_binding(command, None, None).await
    }

    /// Stage an already admitted replacement through the same rollout owner.
    /// The expected predecessor is checked under the same locks as the write.
    pub async fn request_native_update_stage(
        &self,
        command: ModuleStaticDistributionRolloutRequest,
        binding: &crate::ModuleStaticDistributionInstallBinding,
        stage: &ModuleStaticNativeUpdateStage,
    ) -> Result<ModuleStaticDistributionRolloutReceipt, ModuleStaticDistributionRolloutError> {
        if stage.predecessor_rollout_id.is_nil()
            || Uuid::parse_str(&stage.node_id)
                .ok()
                .is_none_or(|id| id.is_nil() || id.to_string() != stage.node_id)
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        self.request_with_install_binding(command, Some(binding), Some(stage))
            .await
    }

    async fn authorize_rollout_request(
        &self,
        tx: &DatabaseTransaction,
        command: &ModuleStaticDistributionRolloutRequest,
        stage: Option<&ModuleStaticNativeUpdateStage>,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        match stage {
            Some(stage) => {
                self.authorizer
                    .authorize_native_update_stage(tx, command, stage)
                    .await?;
                if rollout_lease_database_now(tx).await? >= stage.expires_at {
                    return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                        "native update staging evidence expired".into(),
                    ));
                }
                Ok(())
            }
            None => self.authorizer.authorize_request(tx, command).await,
        }
    }

    async fn request_with_install_binding(
        &self,
        command: ModuleStaticDistributionRolloutRequest,
        binding: Option<&crate::ModuleStaticDistributionInstallBinding>,
        update_stage: Option<&ModuleStaticNativeUpdateStage>,
    ) -> Result<ModuleStaticDistributionRolloutReceipt, ModuleStaticDistributionRolloutError> {
        validate_request(&command)?;
        if command.installer_preparation_digest.is_some() != binding.is_some()
            || binding.is_some_and(|binding| {
                binding.distribution_release_id != command.distribution_release_id
            })
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let request_digest = match update_stage {
            Some(stage) => crate::idempotency::semantic_request_digest(&(
                "rustok.static_distribution.native_update_stage",
                &command,
                stage,
            )),
            None => crate::idempotency::semantic_request_digest(&command),
        }
        .map_err(promotion_error)?;
        let principal_id = command.context.actor_id.to_string();
        let preflight = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&preflight)
            .await
            .map_err(store_error)?;
        self.authorize_rollout_request(&preflight, &command, update_stage)
            .await?;
        if binding.is_some() {
            let bound_release =
                load_release_record(&preflight, command.distribution_release_id, false)
                    .await
                    .map_err(release_error)?;
            validate_install_binding(&bound_release, binding)?;
        }
        if let Some(operation) = load_operation(
            &preflight,
            command.context.idempotency_key,
            "request",
            &request_digest,
            &principal_id,
            Some(&command.context),
        )
        .await?
        {
            let receipt = replay_request(&operation, "request")?;
            self.authorize_rollout_request(&preflight, &command, update_stage)
                .await?;
            preflight.commit().await.map_err(store_error)?;
            return Ok(receipt);
        }
        let release_state = load_release_state(&preflight, false)
            .await
            .map_err(release_error)?;
        if release_state.revision != command.expected_release_state_revision {
            // An exact request may have committed between these READ COMMITTED reads.
            if let Some(operation) = load_operation(
                &preflight,
                command.context.idempotency_key,
                "request",
                &request_digest,
                &principal_id,
                Some(&command.context),
            )
            .await?
            {
                let receipt = replay_request(&operation, "request")?;
                self.authorize_rollout_request(&preflight, &command, update_stage)
                    .await?;
                preflight.commit().await.map_err(store_error)?;
                return Ok(receipt);
            }
            return Err(ModuleStaticDistributionRolloutError::ReleaseRevisionConflict);
        }
        let release = load_release_record(&preflight, command.distribution_release_id, false)
            .await
            .map_err(release_error)?;
        validate_release(&release, &command)?;
        validate_install_binding(&release, binding)?;
        preflight.commit().await.map_err(store_error)?;
        // Resolve the topology without holding owner or authority locks.
        let topology = self
            .topology
            .resolve(&release, &command.policy_revision)
            .await
            .map_err(ModuleStaticDistributionRolloutError::TopologyResolution)?;
        validate_topology(&topology, &release)?;

        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        self.authorize_rollout_request(&transaction, &command, update_stage)
            .await?;
        if let Some(operation) = reserve_operation(
            &transaction,
            command.context.idempotency_key,
            "request",
            &request_digest,
            &principal_id,
            Some(&command.context),
        )
        .await?
        {
            let receipt = replay_request(&operation, "request")?;
            self.authorize_rollout_request(&transaction, &command, update_stage)
                .await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(receipt);
        }
        let locked_release_state = load_release_state(&transaction, true)
            .await
            .map_err(release_error)?;
        if locked_release_state != release_state {
            return Err(ModuleStaticDistributionRolloutError::ReleaseRevisionConflict);
        }
        let locked_release =
            load_release_record(&transaction, command.distribution_release_id, true)
                .await
                .map_err(release_error)?;
        if locked_release != release {
            return Err(ModuleStaticDistributionRolloutError::ReleaseChanged);
        }
        let state = load_rollout_state(&transaction, true).await?;
        if state.revision != command.expected_rollout_state_revision {
            return Err(ModuleStaticDistributionRolloutError::RevisionConflict {
                expected: command.expected_rollout_state_revision,
                current: state.revision,
            });
        }
        ensure_distribution_lifecycle_quiescence(&transaction).await?;
        let prior_desired = match state.desired_id {
            Some(rollout_id) => Some(load_rollout(&transaction, rollout_id, true).await?),
            None => None,
        };
        if prior_desired.as_ref().is_some_and(|rollout| {
            matches!(
                rollout.status,
                ModuleStaticDistributionRolloutStatus::Preparing
                    | ModuleStaticDistributionRolloutStatus::Activating
            )
        }) {
            return Err(ModuleStaticDistributionRolloutError::RolloutInProgress);
        }
        let predecessor = match state.observed_id {
            Some(rollout_id) => Some(load_rollout(&transaction, rollout_id, true).await?),
            None => None,
        };
        validate_serving_predecessor(&transaction, &locked_release_state, predecessor.as_ref())
            .await?;
        if let Some(stage) = update_stage {
            let now = rollout_lease_database_now(&transaction).await?;
            if now >= stage.expires_at {
                return Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "native update staging evidence expired".into(),
                ));
            }
            let incumbent = predecessor
                .as_ref()
                .filter(|current| {
                    current.rollout_id == stage.predecessor_rollout_id
                        && state.converged_id() == Some(current.rollout_id)
                        && current.status == ModuleStaticDistributionRolloutStatus::Converged
                        && current.executor_mode
                            == ModuleStaticDistributionExecutorMode::StaticNative
                        && locked_release_state.active_release_id
                            == Some(current.distribution_release_id)
                })
                .ok_or(ModuleStaticDistributionRolloutError::StaleRollout)?;
            if !matches!(
                (&incumbent.assignments[..], &topology.assignments[..]),
                ([old], [next]) if old.node_id == stage.node_id
                    && next.node_id == stage.node_id
                    && old.role == ModuleStaticDistributionRole::Monolith
                    && next.role == ModuleStaticDistributionRole::Monolith
                    && old.phase == ModuleReconciliationPhase::Active
                    && old.active_claim_id.is_some()
                    && old.claimed_by_agent.is_some()
                    && old.claim_expires_at.is_some_and(|expiry| expiry > now)
                    && old.candidate_artifact_digest != next.candidate_artifact_digest
            ) {
                return Err(ModuleStaticDistributionRolloutError::StaleRollout);
            }
        }
        if predecessor.as_ref().is_some_and(|rollout| {
            rollout.status == ModuleStaticDistributionRolloutStatus::Converged
                && rollout.distribution_release_id == release.distribution_release_id
                && rollout.topology_digest == topology.topology_digest
                && rollout.policy_revision == command.policy_revision
        }) {
            return Err(ModuleStaticDistributionRolloutError::NoRolloutChange);
        }
        // The head may be empty after revocation. Reuse neither a historical
        // revision nor the first-install execution authority associated with 1.
        let rollout_revision = next_rollout_revision(&transaction).await?;
        let rollout_state_revision = state
            .revision
            .checked_add(1)
            .ok_or(ModuleStaticDistributionRolloutError::RevisionOverflow)?;
        let rollout_id = self.infrastructure.new_id();
        insert_rollout(
            &transaction,
            RolloutInsert {
                rollout_id,
                predecessor_rollout_id: predecessor.as_ref().map(|rollout| rollout.rollout_id),
                rollout_revision,
                release: &release,
                topology: &topology,
                command: &command,
                transition_kind: ModuleStaticDistributionTransitionKind::Update,
            },
        )
        .await?;
        insert_rollout_assignments(
            &transaction,
            rollout_id,
            &topology.assignments,
            predecessor.as_ref(),
        )
        .await?;
        advance_rollout_state(
            &transaction,
            state.revision,
            rollout_state_revision,
            Some(rollout_id),
            state.observed_id,
        )
        .await?;
        let receipt = ModuleStaticDistributionRolloutReceipt {
            rollout_id,
            rollout_revision,
            rollout_state_revision,
            status: ModuleStaticDistributionRolloutStatus::Preparing,
            created: true,
        };
        complete_request_operation(&transaction, command.context.idempotency_key, &receipt).await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &command.context,
                    DomainEvent::ModuleStaticDistributionRolloutRequested {
                        rollout_id,
                        predecessor_rollout_id: predecessor.map(|rollout| rollout.rollout_id),
                        distribution_release_id: release.distribution_release_id,
                        rollout_revision,
                        rollout_state_revision,
                        composition_revision: release.composition_revision,
                        composition_digest: release.composition_digest,
                        bundle_root_digest: release.evidence.bundle_root_digest,
                        role_set_digest: release.evidence.role_set_digest,
                        topology_digest: topology.topology_digest,
                        policy_revision: command.policy_revision.clone(),
                        target_assignments: u32::try_from(topology.assignments.len())
                            .map_err(|_| ModuleStaticDistributionRolloutError::InvalidTopology)?,
                        executor_mode: "static_native".to_string(),
                    },
                ),
            )
            .await
            .map_err(store_error)?;
        self.authorize_rollout_request(&transaction, &command, update_stage)
            .await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }

    pub async fn recover(
        &self,
        command: ModuleStaticDistributionRecoveryRequest,
    ) -> Result<ModuleStaticDistributionRolloutReceipt, ModuleStaticDistributionRolloutError> {
        validate_recovery_request(&command)?;
        let request_digest =
            crate::idempotency::semantic_request_digest(&command).map_err(promotion_error)?;
        let principal_id = command.context.actor_id.to_string();
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_recovery(&transaction, &command)
            .await?;
        if let Some(operation) = reserve_operation(
            &transaction,
            command.context.idempotency_key,
            "recovery",
            &request_digest,
            &principal_id,
            Some(&command.context),
        )
        .await?
        {
            let receipt = replay_request(&operation, "recovery")?;
            self.authorizer
                .authorize_recovery(&transaction, &command)
                .await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(receipt);
        }
        let release_state = load_release_state(&transaction, true)
            .await
            .map_err(release_error)?;
        if release_state.revision != command.expected_release_state_revision {
            return Err(ModuleStaticDistributionRolloutError::ReleaseRevisionConflict);
        }
        let state = load_rollout_state(&transaction, true).await?;
        if state.revision != command.expected_rollout_state_revision
            || state.desired_id != Some(command.current_rollout_id)
        {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        ensure_distribution_lifecycle_quiescence(&transaction).await?;
        let current = load_rollout(&transaction, command.current_rollout_id, true).await?;
        if current.transition_kind == ModuleStaticDistributionTransitionKind::Recovery {
            return Err(ModuleStaticDistributionRolloutError::RecoveryUnavailable);
        }
        let predecessor_rollout_id = current
            .predecessor_rollout_id
            .ok_or(ModuleStaticDistributionRolloutError::RecoveryUnavailable)?;
        let predecessor = load_rollout(&transaction, predecessor_rollout_id, true).await?;
        let target_release =
            load_release_record(&transaction, predecessor.distribution_release_id, true)
                .await
                .map_err(release_error)?;
        let source_release =
            load_release_record(&transaction, current.distribution_release_id, true)
                .await
                .map_err(release_error)?;
        let accepted_regression = current.status
            == ModuleStaticDistributionRolloutStatus::Converged
            && state.converged_id() == Some(current.rollout_id)
            && source_release.status == ModuleStaticDistributionReleaseStatus::Active
            && predecessor.status == ModuleStaticDistributionRolloutStatus::Superseded
            && target_release.status == ModuleStaticDistributionReleaseStatus::Superseded
            && release_state.active_release_id == Some(source_release.distribution_release_id);
        let partial_rollout_failure = current.status
            == ModuleStaticDistributionRolloutStatus::Failed
            && state.observed_id == Some(predecessor.rollout_id)
            && source_release.status == ModuleStaticDistributionReleaseStatus::Admitted
            && predecessor.status == ModuleStaticDistributionRolloutStatus::Converged
            && target_release.status == ModuleStaticDistributionReleaseStatus::Active
            && release_state.active_release_id == Some(target_release.distribution_release_id);
        if (!accepted_regression && !partial_rollout_failure)
            || predecessor.distribution_release_id == current.distribution_release_id
            || !release_matches_rollout(&target_release, &predecessor)
            || !release_matches_rollout(&source_release, &current)
            || predecessor.assignments.len() != current.assignments.len()
            || current.assignments.iter().any(|assignment| {
                assignment
                    .predecessor_artifact_digest
                    .as_ref()
                    .is_none_or(|digest| {
                        !predecessor.assignments.iter().any(|candidate| {
                            candidate.node_id == assignment.node_id
                                && candidate.role == assignment.role
                                && candidate.candidate_artifact_digest == *digest
                        })
                    })
            })
        {
            return Err(ModuleStaticDistributionRolloutError::RecoveryUnavailable);
        }
        let assignments = predecessor
            .assignments
            .iter()
            .map(|assignment| ModuleStaticDistributionAssignment {
                node_id: assignment.node_id.clone(),
                role: assignment.role,
                candidate_artifact_digest: assignment.candidate_artifact_digest.clone(),
            })
            .collect::<Vec<_>>();
        let topology_digest =
            module_static_distribution_topology_digest(&current.topology_reference, &assignments)?;
        let topology = ModuleStaticDistributionTopologySnapshot {
            topology_reference: current.topology_reference.clone(),
            topology_digest,
            assignments,
        };
        validate_topology(&topology, &target_release)?;

        let rollout_revision = next_rollout_revision(&transaction).await?;
        let rollout_state_revision = state
            .revision
            .checked_add(1)
            .ok_or(ModuleStaticDistributionRolloutError::RevisionOverflow)?;
        let rollout_id = self.infrastructure.new_id();
        let request = ModuleStaticDistributionRolloutRequest {
            distribution_release_id: target_release.distribution_release_id,
            expected_release_state_revision: command.expected_release_state_revision,
            expected_distribution_release_revision: target_release.release_revision,
            expected_rollout_state_revision: command.expected_rollout_state_revision,
            policy_revision: command.policy_revision.clone(),
            installer_preparation_digest: None,
            context: command.context.clone(),
        };
        insert_rollout(
            &transaction,
            RolloutInsert {
                rollout_id,
                predecessor_rollout_id: Some(current.rollout_id),
                rollout_revision,
                release: &target_release,
                topology: &topology,
                command: &request,
                transition_kind: ModuleStaticDistributionTransitionKind::Recovery,
            },
        )
        .await?;
        insert_rollout_assignments(&transaction, rollout_id, &topology.assignments, None).await?;
        advance_rollout_state(
            &transaction,
            state.revision,
            rollout_state_revision,
            Some(rollout_id),
            state.observed_id,
        )
        .await?;
        let receipt = ModuleStaticDistributionRolloutReceipt {
            rollout_id,
            rollout_revision,
            rollout_state_revision,
            status: ModuleStaticDistributionRolloutStatus::Preparing,
            created: true,
        };
        complete_request_operation(&transaction, command.context.idempotency_key, &receipt).await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &command.context,
                    DomainEvent::ModuleStaticDistributionRecoveryRequested {
                        rollout_id,
                        predecessor_rollout_id: current.rollout_id,
                        from_release_id: current.distribution_release_id,
                        target_release_id: target_release.distribution_release_id,
                        rollout_revision,
                        rollout_state_revision,
                        topology_digest: topology.topology_digest,
                        policy_revision: request.policy_revision,
                        reason: command.reason.clone(),
                    },
                ),
            )
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_recovery(&transaction, &command)
            .await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }
}

impl<A, T> SeaOrmModuleStaticDistributionRolloutService<A, T>
where
    A: ModuleStaticDistributionRolloutAuthorizer,
{
    /// Returns one exact owner-issued role assignment for the authenticated
    /// node agent. A stale lease may be reclaimed after the agent process
    /// dies; an active lease is never handed to a second agent.
    pub async fn claim_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        self.claim_in_scope(command, ClaimScope::Full).await
    }

    async fn claim_in_scope(
        &self,
        command: ModuleStaticDistributionAssignmentClaimCommand,
        scope: ClaimScope,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        validate_assignment_claim(&command)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_assignment_claim(&transaction, &command)
            .await?;
        // All rollout paths lock the release head before the rollout head.
        load_release_state(&transaction, true)
            .await
            .map_err(release_error)?;
        let state = load_rollout_state(&transaction, true).await?;
        let Some(rollout_id) = state.desired_id else {
            self.authorizer
                .authorize_assignment_claim(&transaction, &command)
                .await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(None);
        };
        let rollout = load_rollout(&transaction, rollout_id, true).await?;
        let scope = scope.for_rollout(&rollout);
        if !scope.permits_rollout(rollout.status) {
            self.authorizer
                .authorize_assignment_claim(&transaction, &command)
                .await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(None);
        }
        validate_rollout_release_identity(&transaction, &rollout).await?;
        let selection_time = rollout_lease_database_now(&transaction).await?;
        let Some(mut assignment) = load_next_assignment_for_node(
            &transaction,
            rollout_id,
            scope.phases(rollout.status),
            &command.node_id,
            &command.agent_id,
            &selection_time,
        )
        .await?
        else {
            self.authorizer
                .authorize_assignment_claim(&transaction, &command)
                .await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(None);
        };
        // Claim replay is deliberately exact. An agent can lose the response
        // after the owner commits a lease; returning the same lease lets its
        // local journal resume work without a second rollout assignment.
        // The selected row is locked. Re-evaluate the lease on the database
        // clock, rather than replaying an expired claim for the same agent.
        let now = rollout_lease_database_now(&transaction).await?;
        if let Some((claim_id, lease_expires_at)) =
            replayable_assignment_claim(&assignment, &command.agent_id, now)
        {
            self.authorizer
                .authorize_assignment_claim(&transaction, &command)
                .await?;
            ensure_rollout_lease_live(&transaction, lease_expires_at).await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(Some(ModuleStaticDistributionAssignmentWorkItem {
                claim_id,
                lease_expires_at,
                expected_observation_revision: assignment.observation_revision,
                rollout: rollout_work_identity(&rollout),
                assignment,
            }));
        }
        let claim_id = self.infrastructure.new_id();
        let lease_expires_at = claim_rollout_assignment(
            &transaction,
            rollout_id,
            rollout.status,
            &assignment,
            claim_id,
            &command.agent_id,
        )
        .await?;
        assignment.active_claim_id = Some(claim_id);
        assignment.claimed_by_agent = Some(command.agent_id.clone());
        assignment.claim_expires_at = Some(lease_expires_at);
        self.authorizer
            .authorize_assignment_claim(&transaction, &command)
            .await?;
        ensure_rollout_lease_live(&transaction, lease_expires_at).await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(Some(ModuleStaticDistributionAssignmentWorkItem {
            claim_id,
            lease_expires_at,
            expected_observation_revision: assignment.observation_revision,
            rollout: rollout_work_identity(&rollout),
            assignment,
        }))
    }

    /// Renews an exact owner-issued assignment lease. This does not change
    /// desired identity or serving state.
    pub async fn heartbeat_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<
        ModuleStaticDistributionAssignmentHeartbeatReceipt,
        ModuleStaticDistributionRolloutError,
    > {
        self.heartbeat_in_scope(command, ClaimScope::Full).await
    }

    async fn heartbeat_in_scope(
        &self,
        command: ModuleStaticDistributionAssignmentHeartbeatCommand,
        scope: ClaimScope,
    ) -> Result<
        ModuleStaticDistributionAssignmentHeartbeatReceipt,
        ModuleStaticDistributionRolloutError,
    > {
        validate_assignment_heartbeat(&command)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_assignment_heartbeat(&transaction, &command)
            .await?;
        // Match request/claim/report lock order. A native predecessor may
        // only renew its existing Active lease while its replacement is staged.
        load_release_state(&transaction, true)
            .await
            .map_err(release_error)?;
        let state = load_rollout_state(&transaction, true).await?;
        let rollout_id = state
            .desired_id
            .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
        let rollout = load_rollout(&transaction, rollout_id, true).await?;
        let desired_scope = scope.for_rollout(&rollout);
        let renewal = if desired_scope.permits_rollout(rollout.status) {
            validate_rollout_release_identity(&transaction, &rollout).await?;
            heartbeat_rollout_assignment_in_phases(
                &transaction,
                rollout_id,
                &command,
                desired_scope.phases(rollout.status),
            )
            .await
        } else {
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        };
        let lease_expires_at = match renewal {
            Err(ModuleStaticDistributionRolloutError::ClaimConflict) => {
                let old = retained_native_predecessor(&transaction, scope, &state, &rollout)
                    .await?
                    .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?;
                heartbeat_rollout_assignment_in_phases(
                    &transaction,
                    old.rollout_id,
                    &command,
                    "('active')",
                )
                .await?
            }
            other => other?,
        };
        self.authorizer
            .authorize_assignment_heartbeat(&transaction, &command)
            .await?;
        let lease_checked_at = rollout_lease_database_now(&transaction).await?;
        let receipt = ModuleStaticDistributionAssignmentHeartbeatReceipt {
            claim_id: command.claim_id,
            lease_expires_at,
            lease_checked_at,
        };
        if receipt.remaining_window().is_none() {
            return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
        }
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }

    pub async fn report(
        &self,
        command: ModuleStaticDistributionAssignmentReport,
    ) -> Result<ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionRolloutError>
    {
        self.report_in_scope(command, ClaimScope::Full).await
    }

    async fn report_in_scope(
        &self,
        command: ModuleStaticDistributionAssignmentReport,
        scope: ClaimScope,
    ) -> Result<ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionRolloutError>
    {
        validate_report(&command)?;
        let request_digest =
            crate::idempotency::semantic_request_digest(&command).map_err(promotion_error)?;
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_report(&transaction, &command)
            .await?;
        if let Some(operation) = reserve_operation(
            &transaction,
            command.idempotency_key,
            "report",
            &request_digest,
            &command.agent_id,
            None,
        )
        .await?
        {
            let receipt = replay_report(&operation)?;
            self.authorizer
                .authorize_report(&transaction, &command)
                .await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(receipt);
        }
        let release_state = load_release_state(&transaction, true)
            .await
            .map_err(release_error)?;
        let state = load_rollout_state(&transaction, true).await?;
        let desired_id = state
            .desired_id
            .ok_or(ModuleStaticDistributionRolloutError::StaleRollout)?;
        let desired = load_rollout(&transaction, desired_id, true).await?;
        let retained = command.rollout_id != desired_id;
        let rollout = if retained {
            if state.observed_id != Some(command.rollout_id)
                || command.phase != ModuleReconciliationPhase::Failed
            {
                return Err(ModuleStaticDistributionRolloutError::StaleRollout);
            }
            retained_native_predecessor(&transaction, scope, &state, &desired)
                .await?
                .ok_or(ModuleStaticDistributionRolloutError::StaleRollout)?
        } else {
            desired
        };
        if matches!(
            rollout.status,
            ModuleStaticDistributionRolloutStatus::Failed
                | ModuleStaticDistributionRolloutStatus::Superseded
        ) {
            return Err(ModuleStaticDistributionRolloutError::TerminalRollout);
        }
        let current_release =
            load_release_record(&transaction, rollout.distribution_release_id, true)
                .await
                .map_err(release_error)?;
        let recovery_source_release =
            if rollout.transition_kind == ModuleStaticDistributionTransitionKind::Recovery {
                let predecessor_rollout_id = rollout
                    .predecessor_rollout_id
                    .ok_or(ModuleStaticDistributionRolloutError::RecoveryUnavailable)?;
                Some(
                    load_rollout(&transaction, predecessor_rollout_id, false)
                        .await?
                        .distribution_release_id,
                )
            } else {
                None
            };
        let recovery_source_record = match recovery_source_release {
            Some(source_release_id) => Some(
                load_release_record(&transaction, source_release_id, true)
                    .await
                    .map_err(release_error)?,
            ),
            None => None,
        };
        if rollout.transition_kind == ModuleStaticDistributionTransitionKind::Recovery
            && release_state.revision == rollout.release_state_revision_at_request
            && matches!(
                rollout.status,
                ModuleStaticDistributionRolloutStatus::Preparing
                    | ModuleStaticDistributionRolloutStatus::Activating
            )
        {
            validate_recovery_lineage(&transaction, &rollout).await?;
        }
        if !rollout_release_identity_valid(
            &rollout,
            &release_state,
            &current_release,
            recovery_source_record.as_ref(),
        ) {
            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
        }
        validate_report_identity(&command, &rollout)?;
        let assignment = load_rollout_assignment(
            &transaction,
            command.rollout_id,
            &command.node_id,
            command.role,
            true,
        )
        .await?;
        let now = rollout_lease_database_now(&transaction).await?;
        if assignment.active_claim_id != Some(command.claim_id)
            || assignment.claimed_by_agent.as_deref() != Some(command.agent_id.as_str())
            || assignment
                .claim_expires_at
                .is_none_or(|expires_at| expires_at <= now)
        {
            return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
        }
        if assignment.observation_revision != command.expected_observation_revision {
            return Err(
                ModuleStaticDistributionRolloutError::ObservationRevisionConflict {
                    expected: command.expected_observation_revision,
                    current: assignment.observation_revision,
                },
            );
        }
        if assignment.candidate_artifact_digest != command.candidate_artifact_digest {
            return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
        }
        scope.for_rollout(&rollout).validate_report_transition(
            assignment.phase,
            command.phase,
            rollout.status,
        )?;
        validate_transition(assignment.phase, command.phase, rollout.status)?;
        let observation_revision = assignment
            .observation_revision
            .checked_add(1)
            .ok_or(ModuleStaticDistributionRolloutError::RevisionOverflow)?;
        update_rollout_assignment(
            &transaction,
            &command,
            observation_revision,
            &request_digest,
            &now,
        )
        .await?;

        let phase_counts = load_phase_counts(&transaction, command.rollout_id).await?;
        let target_assignments = usize::from(rollout.target_assignment_count);
        let mut next_status = rollout.status;
        let mut state_revision = state.revision;
        let mut observed_rollout_id = state.observed_id;
        let mut status_failure = None;
        let mut invalidated_candidate = None;
        let mut release_convergence = None;
        if command.phase == ModuleReconciliationPhase::Failed {
            status_failure = command.failure.clone();
            next_status = if rollout.status == ModuleStaticDistributionRolloutStatus::Converged {
                observed_rollout_id = None;
                ModuleStaticDistributionRolloutStatus::Degraded
            } else if rollout.status == ModuleStaticDistributionRolloutStatus::Degraded {
                // Degraded is the recoverable state: additional failed
                // observations deepen the drift evidence but do not turn
                // the rollout terminal while its failed assignments can
                // still be re-prepared under fresh claims.
                ModuleStaticDistributionRolloutStatus::Degraded
            } else {
                ModuleStaticDistributionRolloutStatus::Failed
            };
        } else if matches!(
            rollout.status,
            ModuleStaticDistributionRolloutStatus::Preparing
                | ModuleStaticDistributionRolloutStatus::Degraded
        ) && phase_counts.ready_for_activation() == target_assignments
        {
            next_status = ModuleStaticDistributionRolloutStatus::Activating;
        } else if rollout.status == ModuleStaticDistributionRolloutStatus::Activating
            && phase_counts.active == target_assignments
        {
            next_status = ModuleStaticDistributionRolloutStatus::Converged;
            observed_rollout_id = Some(rollout.rollout_id);
            let from_release_id = release_state.active_release_id;
            // Reconvergence after recoverable drift reaches this branch
            // with this operation's release already committed as the
            // active head. Restoring the observed head is the whole
            // effect; committing (or re-announcing activation) again
            // would be a second, false release transition.
            if from_release_id != Some(rollout.distribution_release_id) {
                let release_state_revision = match rollout.transition_kind {
                    ModuleStaticDistributionTransitionKind::Update => {
                        let predecessor = match rollout.predecessor_rollout_id {
                            Some(id) => Some(load_rollout(&transaction, id, true).await?),
                            None => None,
                        };
                        if state.observed_id != rollout.predecessor_rollout_id {
                            return Err(ModuleStaticDistributionRolloutError::StaleRollout);
                        }
                        validate_serving_predecessor(
                            &transaction,
                            &release_state,
                            predecessor.as_ref(),
                        )
                        .await?;
                        crate::distribution_release::commit_admitted_release(
                            &transaction,
                            rollout.release_state_revision_at_request,
                            from_release_id,
                            rollout.distribution_release_id,
                        )
                        .await
                        .map_err(release_error)?
                    }
                    ModuleStaticDistributionTransitionKind::Recovery => {
                        let from_release_id = from_release_id
                            .ok_or(ModuleStaticDistributionRolloutError::RecoveryUnavailable)?;
                        validate_recovery_lineage(&transaction, &rollout).await?;
                        commit_recovery_release(
                            &transaction,
                            rollout.release_state_revision_at_request,
                            from_release_id,
                            rollout.distribution_release_id,
                        )
                        .await
                        .map_err(release_error)?
                    }
                };
                release_convergence = Some((from_release_id, release_state_revision));
            }
        }

        if retained && next_status == ModuleStaticDistributionRolloutStatus::Degraded {
            let candidate = load_rollout(&transaction, desired_id, true).await?;
            if matches!(
                candidate.status,
                ModuleStaticDistributionRolloutStatus::Preparing
                    | ModuleStaticDistributionRolloutStatus::Activating
            ) {
                let failure = ModuleReconciliationFailure {
                    code: "serving_predecessor_unhealthy".into(),
                    detail:
                        "the exact serving predecessor lost its healthy observation during staging"
                            .into(),
                };
                update_rollout_status(
                    &transaction,
                    candidate.rollout_id,
                    candidate.status,
                    ModuleStaticDistributionRolloutStatus::Failed,
                    Some(&failure),
                )
                .await?;
                invalidated_candidate = Some((candidate, failure));
            }
        }
        if next_status != rollout.status {
            state_revision = state
                .revision
                .checked_add(1)
                .ok_or(ModuleStaticDistributionRolloutError::RevisionOverflow)?;
            update_rollout_status(
                &transaction,
                rollout.rollout_id,
                rollout.status,
                next_status,
                status_failure.as_ref(),
            )
            .await?;
            if next_status == ModuleStaticDistributionRolloutStatus::Converged
                && let Some(previous_observed) = state
                    .observed_id
                    .filter(|rollout_id| *rollout_id != rollout.rollout_id)
            {
                supersede_rollout(&transaction, previous_observed).await?;
            }
            advance_rollout_state(
                &transaction,
                state.revision,
                state_revision,
                state.desired_id,
                observed_rollout_id,
            )
            .await?;
        }
        if let Some((from_release_id, release_state_revision)) = release_convergence {
            let event = match rollout.transition_kind {
                ModuleStaticDistributionTransitionKind::Update => {
                    DomainEvent::ModuleStaticDistributionReleaseActivated {
                        distribution_release_id: rollout.distribution_release_id,
                        predecessor_release_id: from_release_id,
                        rollout_id: rollout.rollout_id,
                        release_state_revision,
                    }
                }
                ModuleStaticDistributionTransitionKind::Recovery => {
                    DomainEvent::ModuleStaticDistributionRecoveryConverged {
                        rollout_id: rollout.rollout_id,
                        from_release_id: recovery_source_release
                            .ok_or(ModuleStaticDistributionRolloutError::RecoveryUnavailable)?,
                        target_release_id: rollout.distribution_release_id,
                        release_state_revision,
                        rollout_state_revision: state_revision,
                    }
                }
            };
            self.infrastructure
                .write_event(
                    &transaction,
                    self.infrastructure.event_envelope(None, None, event),
                )
                .await
                .map_err(store_error)?;
        }

        let receipt = ModuleStaticDistributionAssignmentReportReceipt {
            rollout_id: rollout.rollout_id,
            rollout_revision: rollout.rollout_revision,
            rollout_state_revision: state_revision,
            rollout_status: next_status,
            node_id: command.node_id.clone(),
            role: command.role,
            observation_revision,
            phase: command.phase,
            created: true,
        };
        complete_report_operation(&transaction, command.idempotency_key, &receipt).await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope(
                    None,
                    None,
                    DomainEvent::ModuleStaticDistributionAssignmentObserved {
                        rollout_id: rollout.rollout_id,
                        node_id: command.node_id.clone(),
                        role: command.role.as_str().to_string(),
                        candidate_artifact_digest: command.candidate_artifact_digest.clone(),
                        reporter_id: command.agent_id.clone(),
                        observation_revision,
                        phase: command.phase.as_str().to_string(),
                        report_digest: request_digest,
                    },
                ),
            )
            .await
            .map_err(store_error)?;
        if next_status != rollout.status {
            self.infrastructure
                .write_event(
                    &transaction,
                    self.infrastructure.event_envelope(
                        None,
                        None,
                        DomainEvent::ModuleStaticDistributionRolloutStatusChanged {
                            rollout_id: rollout.rollout_id,
                            distribution_release_id: rollout.distribution_release_id,
                            rollout_revision: rollout.rollout_revision,
                            rollout_state_revision: state_revision,
                            status: next_status.as_str().to_string(),
                            observed_rollout_id,
                            failure_code: if matches!(
                                next_status,
                                ModuleStaticDistributionRolloutStatus::Failed
                                    | ModuleStaticDistributionRolloutStatus::Degraded
                            ) {
                                status_failure.map(|failure| failure.code)
                            } else {
                                None
                            },
                        },
                    ),
                )
                .await
                .map_err(store_error)?;
        }
        if let Some((candidate, failure)) = invalidated_candidate {
            self.infrastructure
                .write_event(
                    &transaction,
                    self.infrastructure.event_envelope(
                        None,
                        None,
                        DomainEvent::ModuleStaticDistributionRolloutStatusChanged {
                            rollout_id: candidate.rollout_id,
                            distribution_release_id: candidate.distribution_release_id,
                            rollout_revision: candidate.rollout_revision,
                            rollout_state_revision: state_revision,
                            status: ModuleStaticDistributionRolloutStatus::Failed
                                .as_str()
                                .into(),
                            observed_rollout_id,
                            failure_code: Some(failure.code),
                        },
                    ),
                )
                .await
                .map_err(store_error)?;
        }
        self.authorizer
            .authorize_report(&transaction, &command)
            .await?;
        ensure_rollout_lease_live(
            &transaction,
            assignment
                .claim_expires_at
                .ok_or(ModuleStaticDistributionRolloutError::ClaimConflict)?,
        )
        .await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }
}

impl<A, T> SeaOrmModuleStaticDistributionRolloutService<A, T>
where
    A: ModuleStaticDistributionRolloutAuthorizer,
    T: ModuleStaticDistributionTopologyResolver,
{
    /// Read install completion with the same database and authenticated
    /// deployment principal used to submit the operation.
    pub async fn observe_install_bound(
        &self,
        command: &ModuleStaticDistributionRolloutRequest,
    ) -> Result<Option<ObservedStaticDistributionRollout>, ModuleStaticDistributionRolloutError>
    {
        validate_request(command)?;
        if command.installer_preparation_digest.is_none() {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_request(&transaction, command)
            .await?;
        // The same head lock order as mutation paths gives a coherent snapshot
        // without preventing host authority from taking its locks first.
        load_release_state(&transaction, true)
            .await
            .map_err(release_error)?;
        load_rollout_state(&transaction, true).await?;
        let observation = observe_static_distribution_rollout(&transaction, command).await?;
        self.authorizer
            .authorize_request(&transaction, command)
            .await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(observation)
    }

    pub async fn state(
        &self,
    ) -> Result<ModuleDesiredObservedState, ModuleStaticDistributionRolloutError> {
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        let state = load_rollout_state(&tx, false).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(state)
    }

    pub async fn get(
        &self,
        rollout_id: Uuid,
    ) -> Result<ModuleStaticDistributionRollout, ModuleStaticDistributionRolloutError> {
        if rollout_id.is_nil() {
            return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
        }
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        let rollout = load_rollout(&tx, rollout_id, false).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(rollout)
    }
}

/// A consistent owner-ledger snapshot, not an agent response and not a
/// release activation authority. The observation is tied to the exact
/// previously admitted command, not a rollout ID supplied by a caller.
pub struct ObservedStaticDistributionRollout {
    rollout: ModuleStaticDistributionRollout,
    release: ModuleStaticDistributionRelease,
}

impl ObservedStaticDistributionRollout {
    pub fn rollout(&self) -> &ModuleStaticDistributionRollout {
        &self.rollout
    }

    pub fn release(&self) -> &ModuleStaticDistributionRelease {
        &self.release
    }
}

/// Observe a specific operation without taking writer locks. A single
/// snapshot prevents mixing a rollout's evidence with a newer release head.
/// None means that the requested rollout is still desired but not converged.
async fn observe_static_distribution_rollout(
    transaction: &DatabaseTransaction,
    command: &ModuleStaticDistributionRolloutRequest,
) -> Result<Option<ObservedStaticDistributionRollout>, ModuleStaticDistributionRolloutError> {
    let request_digest =
        crate::idempotency::semantic_request_digest(command).map_err(promotion_error)?;
    let expected_release_id = command.distribution_release_id;
    let operation = load_operation(
        transaction,
        command.context.idempotency_key,
        "request",
        &request_digest,
        &command.context.actor_id.to_string(),
        Some(&command.context),
    )
    .await?
    .ok_or(ModuleStaticDistributionRolloutError::InstallRolloutCommandMissing)?;
    if operation.correlation_id != Some(command.context.correlation_id) {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    let receipt = replay_request(&operation, "request")?;
    let rollout_id = receipt.rollout_id;
    let state = load_rollout_state(transaction, false).await?;
    if state.desired_id != Some(rollout_id) {
        return Err(ModuleStaticDistributionRolloutError::StaleRollout);
    }
    let rollout = load_rollout(transaction, rollout_id, false).await?;
    if rollout.distribution_release_id != expected_release_id
        || rollout.rollout_revision != receipt.rollout_revision
    {
        return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
    }
    match rollout.status {
        ModuleStaticDistributionRolloutStatus::Preparing
        | ModuleStaticDistributionRolloutStatus::Activating
        | ModuleStaticDistributionRolloutStatus::Degraded => {
            return Ok(None);
        }
        ModuleStaticDistributionRolloutStatus::Failed
        | ModuleStaticDistributionRolloutStatus::Superseded => {
            return Err(ModuleStaticDistributionRolloutError::TerminalRollout);
        }
        ModuleStaticDistributionRolloutStatus::Converged => {}
    }

    let release_state = load_release_state(transaction, false)
        .await
        .map_err(release_error)?;
    let release = load_release_record(transaction, expected_release_id, false)
        .await
        .map_err(release_error)?;
    release
        .evidence
        .validate()
        .map_err(|_| ModuleStaticDistributionRolloutError::ObservationIdentityMismatch)?;
    if state.converged_id() != Some(rollout_id)
        || release_state.active_release_id != Some(expected_release_id)
        || release.status != ModuleStaticDistributionReleaseStatus::Active
        || !release.admission.admitted()
        || release.release_revision != rollout.distribution_release_revision
        || release.composition_revision != rollout.composition_revision
        || release.composition_digest != rollout.composition_digest
        || release.evidence.bundle_reference != rollout.bundle_reference
        || release.evidence.bundle_root_digest != rollout.bundle_root_digest
        || release.evidence.role_set_digest != rollout.role_set_digest
        || rollout.assignments.is_empty()
        || rollout.assignments.len() != usize::from(rollout.target_assignment_count)
        || rollout.failure.is_some()
        || rollout.assignments.iter().any(|assignment| {
            assignment.phase != ModuleReconciliationPhase::Active
                || assignment.failure.is_some()
                || assignment.health_evidence.as_ref().is_none_or(|evidence| {
                    !valid_reference(&evidence.reference) || !valid_digest(&evidence.digest)
                })
                || !release.evidence.roles.iter().any(|role| {
                    role.role == assignment.role
                        && role.artifact_digest == assignment.candidate_artifact_digest
                })
        })
    {
        return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
    }
    if rollout.predecessor_rollout_id.is_some()
        && !native_activation::has_current_activation_or_legacy_observation(
            transaction,
            &rollout,
            state,
            release_state,
        )
        .await?
    {
        return Ok(None);
    }
    Ok(Some(ObservedStaticDistributionRollout { rollout, release }))
}

/// Invalidates desired and observed rollouts when their release is revoked.
/// The caller must invoke this in the same transaction as release-head CAS.
pub(crate) async fn revoke_rollouts_for_release(
    transaction: &DatabaseTransaction,
    infrastructure: &ControlPlaneInfrastructure,
    release_id: Uuid,
    release_state: &ModuleStaticDistributionReleaseState,
    context: &ModuleCommandContext,
    policy_revision: &str,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if context.validate().is_err() || context.tenant_id.is_some() {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    let state = load_rollout_state(transaction, true).await?;
    let mut rollouts = Vec::new();
    if let Some(desired_id) = state.desired_id {
        rollouts.push(load_rollout(transaction, desired_id, true).await?);
    }
    if let Some(observed_id) = state.observed_id
        && state.desired_id != Some(observed_id)
    {
        rollouts.push(load_rollout(transaction, observed_id, true).await?);
    }
    let mut next_state_revision = state.revision;
    let mut desired_rollout_id = state.desired_id;
    let mut observed_rollout_id = state.observed_id;
    let mut status_events = Vec::new();
    for rollout in rollouts {
        let target_revoked = rollout.distribution_release_id == release_id;
        let in_flight = matches!(
            rollout.status,
            ModuleStaticDistributionRolloutStatus::Preparing
                | ModuleStaticDistributionRolloutStatus::Activating
        ) && !(release_state.active_release_id
            == Some(rollout.distribution_release_id)
            && release_state.revision > rollout.release_state_revision_at_request);
        // Even an unrelated revocation advances the release state revision.
        // Such a transition can no longer converge. Settle it rather than
        // leaving a permanently Preparing/Activating desired head.
        let source_revoked = if in_flight {
            match rollout.predecessor_rollout_id {
                Some(id) => {
                    load_rollout(transaction, id, false)
                        .await?
                        .distribution_release_id
                        == release_id
                }
                None => false,
            }
        } else {
            false
        };
        if !target_revoked && !in_flight {
            continue;
        }
        // Clearing head pointers is required even when the rollout already
        // has a failure/degraded status. Preserve the earlier failure record
        // instead of rewriting it as a fictitious new status transition.
        let next_status = match rollout.status {
            ModuleStaticDistributionRolloutStatus::Preparing
            | ModuleStaticDistributionRolloutStatus::Activating => {
                Some(ModuleStaticDistributionRolloutStatus::Failed)
            }
            ModuleStaticDistributionRolloutStatus::Converged => {
                Some(ModuleStaticDistributionRolloutStatus::Degraded)
            }
            ModuleStaticDistributionRolloutStatus::Failed
            | ModuleStaticDistributionRolloutStatus::Degraded
            | ModuleStaticDistributionRolloutStatus::Superseded => None,
        };
        if let Some(next_status) = next_status {
            let failure = ModuleReconciliationFailure {
                code: if target_revoked || source_revoked {
                    "release_revoked"
                } else {
                    "release_state_changed"
                }
                .to_string(),
                detail: format!(
                    "distribution release state changed by revoking {release_id} under policy `{policy_revision}`"
                ),
            };
            update_rollout_status(
                transaction,
                rollout.rollout_id,
                rollout.status,
                next_status,
                Some(&failure),
            )
            .await?;
            status_events.push((rollout.clone(), next_status, failure));
        }
        next_state_revision = next_state_revision
            .checked_add(1)
            .ok_or(ModuleStaticDistributionRolloutError::RevisionOverflow)?;
        if (target_revoked || source_revoked) && desired_rollout_id == Some(rollout.rollout_id) {
            desired_rollout_id = None;
        }
        if target_revoked && observed_rollout_id == Some(rollout.rollout_id) {
            observed_rollout_id = None;
        }
    }
    if next_state_revision != state.revision {
        advance_rollout_state(
            transaction,
            state.revision,
            next_state_revision,
            desired_rollout_id,
            observed_rollout_id,
        )
        .await?;
        for (rollout, status, failure) in status_events {
            infrastructure
                .write_event(
                    transaction,
                    infrastructure.event_envelope_for_command(
                        context,
                        DomainEvent::ModuleStaticDistributionRolloutStatusChanged {
                            rollout_id: rollout.rollout_id,
                            distribution_release_id: rollout.distribution_release_id,
                            rollout_revision: rollout.rollout_revision,
                            rollout_state_revision: next_state_revision,
                            status: status.as_str().to_string(),
                            observed_rollout_id,
                            failure_code: Some(failure.code),
                        },
                    ),
                )
                .await
                .map_err(store_error)?;
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
struct OperationRecord {
    operation_kind: String,
    request_digest: String,
    principal_id: String,
    correlation_id: Option<Uuid>,
    rollout_id: Option<Uuid>,
    rollout_revision: Option<u64>,
    rollout_state_revision: Option<u64>,
    rollout_status: Option<ModuleStaticDistributionRolloutStatus>,
    node_id: Option<String>,
    role: Option<ModuleStaticDistributionRole>,
    observation_revision: Option<u64>,
    assignment_phase: Option<ModuleReconciliationPhase>,
    completed: bool,
}

#[derive(Default)]
struct PhaseCounts {
    pending: usize,
    prepared: usize,
    healthy: usize,
    active: usize,
    failed: usize,
}

impl PhaseCounts {
    fn ready_for_activation(&self) -> usize {
        self.healthy + self.active
    }
}

#[derive(Debug, Error)]
pub enum ModuleStaticDistributionRolloutError {
    #[error("static distribution rollout command is invalid")]
    InvalidCommand,
    #[error("static distribution topology is invalid")]
    InvalidTopology,
    #[error("static distribution topology resolution failed: {0}")]
    TopologyResolution(#[from] ModuleStaticDistributionTopologyResolveError),
    #[error("static distribution release is not the exact active release revision")]
    ReleaseRevisionConflict,
    #[error("static distribution release changed during rollout request")]
    ReleaseChanged,
    #[error(
        "static distribution rollout state revision conflict: expected {expected}, current {current}"
    )]
    RevisionConflict { expected: u64, current: u64 },
    #[error(
        "static distribution assignment observation revision conflict: expected {expected}, current {current}"
    )]
    ObservationRevisionConflict { expected: u64, current: u64 },
    #[error("a static distribution rollout is already preparing or activating")]
    RolloutInProgress,
    #[error("an unresolved lifecycle hook blocks the static distribution rollout")]
    LifecycleHookInProgress,
    #[error("static distribution rollout does not change release, topology, or policy")]
    NoRolloutChange,
    #[error("static distribution rollout is stale")]
    StaleRollout,
    #[error("static distribution rollout is terminal")]
    TerminalRollout,
    #[error("static distribution rollout was not found")]
    RolloutNotFound,
    #[error("installer rollout command has not been recorded")]
    InstallRolloutCommandMissing,
    #[error("static distribution direct-predecessor recovery is unavailable")]
    RecoveryUnavailable,
    #[error("static distribution rollout assignment was not found")]
    AssignmentNotFound,
    #[error("static distribution rollout assignment claim conflicts or has expired")]
    ClaimConflict,
    #[error("static distribution rollout assignment lease overflow")]
    LeaseOverflow,
    #[error("static distribution assignment report identity does not match the desired rollout")]
    ObservationIdentityMismatch,
    #[error("static distribution assignment phase transition is invalid")]
    InvalidTransition,
    #[error("static distribution rollout idempotency key conflicts with another command")]
    IdempotencyConflict,
    #[error("static distribution rollout revision overflow")]
    RevisionOverflow,
    #[error("static distribution rollout authorization denied: {0}")]
    AuthorizationDenied(String),
    #[error("static distribution rollout store failed: {0}")]
    Store(String),
}

fn validate_request(
    command: &ModuleStaticDistributionRolloutRequest,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if command.distribution_release_id.is_nil()
        || command.expected_release_state_revision == 0
        || command.expected_distribution_release_revision == 0
        || command
            .installer_preparation_digest
            .as_deref()
            .is_some_and(|digest| !valid_digest(digest))
        || !valid_text(&command.policy_revision, MAX_POLICY_REVISION_BYTES)
        || command.context.validate().is_err()
        || command.context.tenant_id.is_some()
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    Ok(())
}

fn validate_recovery_request(
    command: &ModuleStaticDistributionRecoveryRequest,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if command.current_rollout_id.is_nil()
        || command.expected_release_state_revision == 0
        || !valid_text(&command.policy_revision, MAX_POLICY_REVISION_BYTES)
        || !valid_text(&command.reason, MAX_FAILURE_DETAIL_BYTES)
        || command.context.validate().is_err()
        || command.context.tenant_id.is_some()
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    Ok(())
}

fn validate_release(
    release: &ModuleStaticDistributionRelease,
    command: &ModuleStaticDistributionRolloutRequest,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if release.distribution_release_id != command.distribution_release_id
        || release.release_revision != command.expected_distribution_release_revision
        || release.release_revision != command.expected_release_state_revision
        || release.status != ModuleStaticDistributionReleaseStatus::Admitted
        || release
            .items
            .iter()
            .any(|item| item.executor_mode != ModuleStaticDistributionExecutorMode::StaticNative)
    {
        return Err(ModuleStaticDistributionRolloutError::ReleaseRevisionConflict);
    }
    Ok(())
}

fn validate_install_binding(
    release: &ModuleStaticDistributionRelease,
    binding: Option<&crate::ModuleStaticDistributionInstallBinding>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if let Some(binding) = binding
        && (binding.distribution_release_id != release.distribution_release_id
            || binding.preparation_id != release.distribution_build_id
            || binding.bundle_reference != release.evidence.bundle_reference
            || binding.bundle_root_digest != release.evidence.bundle_root_digest
            || binding.role_set_digest != release.evidence.role_set_digest
            || binding.roles != release.evidence.roles)
    {
        return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
    }
    Ok(())
}

fn release_matches_rollout(
    release: &ModuleStaticDistributionRelease,
    rollout: &ModuleStaticDistributionRollout,
) -> bool {
    release.distribution_release_id == rollout.distribution_release_id
        && release.release_revision == rollout.distribution_release_revision
        && release.composition_revision == rollout.composition_revision
        && release.composition_digest == rollout.composition_digest
        && release.evidence.bundle_reference == rollout.bundle_reference
        && release.evidence.bundle_root_digest == rollout.bundle_root_digest
        && release.evidence.role_set_digest == rollout.role_set_digest
        && release.admission.admitted()
        && rollout.assignments.iter().all(|assignment| {
            release.evidence.roles.iter().any(|role| {
                role.role == assignment.role
                    && role.artifact_digest == assignment.candidate_artifact_digest
            })
        })
}

/// The observed serving rollout is the sole direct predecessor authority.
/// Admission-time lineage is only immutable historical evidence.
async fn validate_serving_predecessor(
    tx: &DatabaseTransaction,
    state: &ModuleStaticDistributionReleaseState,
    predecessor: Option<&ModuleStaticDistributionRollout>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    match (state.active_release_id, predecessor) {
        (None, None) => Ok(()),
        (Some(id), Some(predecessor))
            if id == predecessor.distribution_release_id
                && predecessor.status == ModuleStaticDistributionRolloutStatus::Converged =>
        {
            let release = load_release_record(tx, id, true)
                .await
                .map_err(release_error)?;
            if release.status == ModuleStaticDistributionReleaseStatus::Active
                && release_matches_rollout(&release, predecessor)
            {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::StaleRollout)
            }
        }
        _ => Err(ModuleStaticDistributionRolloutError::StaleRollout),
    }
}

async fn validate_recovery_lineage(
    tx: &DatabaseTransaction,
    recovery: &ModuleStaticDistributionRollout,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    validate_recovery_lineage_for(tx, recovery, true).await
}

async fn validate_recovery_lineage_for(
    tx: &DatabaseTransaction,
    recovery: &ModuleStaticDistributionRollout,
    lock_rows: bool,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let source_id = recovery
        .predecessor_rollout_id
        .ok_or(ModuleStaticDistributionRolloutError::RecoveryUnavailable)?;
    let source = load_rollout(tx, source_id, lock_rows).await?;
    let predecessor_id = source
        .predecessor_rollout_id
        .ok_or(ModuleStaticDistributionRolloutError::RecoveryUnavailable)?;
    let predecessor = load_rollout(tx, predecessor_id, lock_rows).await?;
    let source_release = load_release_record(tx, source.distribution_release_id, lock_rows)
        .await
        .map_err(release_error)?;
    let target_release = load_release_record(tx, predecessor.distribution_release_id, lock_rows)
        .await
        .map_err(release_error)?;
    if source.transition_kind != ModuleStaticDistributionTransitionKind::Update
        || source.rollout_revision >= recovery.rollout_revision
        || predecessor.rollout_revision >= source.rollout_revision
        || predecessor.distribution_release_id != recovery.distribution_release_id
        || !release_matches_rollout(&source_release, &source)
        || !release_matches_rollout(&target_release, &predecessor)
        || !release_matches_rollout(&target_release, recovery)
        || source_release.status == ModuleStaticDistributionReleaseStatus::Revoked
        || source.distribution_release_id == predecessor.distribution_release_id
        || predecessor.assignments.len() != recovery.assignments.len()
        || recovery.assignments.iter().any(|target| {
            !predecessor.assignments.iter().any(|old| {
                old.node_id == target.node_id
                    && old.role == target.role
                    && old.candidate_artifact_digest == target.candidate_artifact_digest
            })
        })
    {
        return Err(ModuleStaticDistributionRolloutError::RecoveryUnavailable);
    }
    Ok(())
}

/// Called under the singleton rollout-state writer fence. The durable
/// immutable rollout history, not a nullable desired head, allocates identity.
async fn next_rollout_revision(
    tx: &DatabaseTransaction,
) -> Result<u64, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let row = tx.query_one_raw(Statement::from_string(backend.db_backend(),
        "SELECT COALESCE(MAX(rollout_revision), 0) AS latest FROM module_static_distribution_rollouts".to_owned()))
        .await.map_err(store_error)?.ok_or_else(|| store_error("rollout revision query returned no row"))?;
    let latest = revision_from_row(&row, "latest", true)?;
    latest
        .checked_add(1)
        .filter(|value| *value <= i64::MAX as u64)
        .ok_or(ModuleStaticDistributionRolloutError::RevisionOverflow)
}

#[derive(Serialize)]
struct TopologyDigestInput<'a> {
    contract: &'static str,
    topology_reference: &'a str,
    assignments: &'a [ModuleStaticDistributionAssignment],
}

pub fn module_static_distribution_topology_digest(
    topology_reference: &str,
    assignments: &[ModuleStaticDistributionAssignment],
) -> Result<String, ModuleStaticDistributionRolloutError> {
    digest_json(&TopologyDigestInput {
        contract: TOPOLOGY_DIGEST_CONTRACT,
        topology_reference,
        assignments,
    })
    .map_err(promotion_error)
}

fn validate_topology(
    topology: &ModuleStaticDistributionTopologySnapshot,
    release: &ModuleStaticDistributionRelease,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if !valid_reference(&topology.topology_reference)
        || topology.topology_reference.len() > MAX_REFERENCE_BYTES
        || !valid_digest(&topology.topology_digest)
        || topology.assignments.is_empty()
        || topology.assignments.len() > MAX_TARGET_ASSIGNMENTS
        || topology.assignments.iter().any(|assignment| {
            !valid_text(&assignment.node_id, MAX_NODE_ID_BYTES)
                || !valid_digest(&assignment.candidate_artifact_digest)
                || !release.evidence.roles.iter().any(|role| {
                    role.role == assignment.role
                        && role.artifact_digest == assignment.candidate_artifact_digest
                })
        })
        || topology.assignments.windows(2).any(|assignments| {
            assignment_sort_key(&assignments[0]) >= assignment_sort_key(&assignments[1])
        })
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidTopology);
    }
    let expected_digest = module_static_distribution_topology_digest(
        &topology.topology_reference,
        &topology.assignments,
    )?;
    if topology.topology_digest != expected_digest {
        return Err(ModuleStaticDistributionRolloutError::InvalidTopology);
    }
    Ok(())
}

fn assignment_sort_key(assignment: &ModuleStaticDistributionAssignment) -> (&str, u8, &str) {
    (
        assignment.node_id.as_str(),
        role_ordinal(assignment.role),
        assignment.candidate_artifact_digest.as_str(),
    )
}

const fn role_ordinal(role: ModuleStaticDistributionRole) -> u8 {
    match role {
        ModuleStaticDistributionRole::Monolith => 0,
        ModuleStaticDistributionRole::Api => 1,
        ModuleStaticDistributionRole::AdminSsr => 2,
        ModuleStaticDistributionRole::StorefrontSsr => 3,
        ModuleStaticDistributionRole::Worker => 4,
        ModuleStaticDistributionRole::Registry => 5,
    }
}

fn parse_role(
    value: &str,
) -> Result<ModuleStaticDistributionRole, ModuleStaticDistributionRolloutError> {
    match value {
        "monolith" => Ok(ModuleStaticDistributionRole::Monolith),
        "api" => Ok(ModuleStaticDistributionRole::Api),
        "admin_ssr" => Ok(ModuleStaticDistributionRole::AdminSsr),
        "storefront_ssr" => Ok(ModuleStaticDistributionRole::StorefrontSsr),
        "worker" => Ok(ModuleStaticDistributionRole::Worker),
        "registry" => Ok(ModuleStaticDistributionRole::Registry),
        _ => Err(ModuleStaticDistributionRolloutError::Store(
            "static distribution assignment role is invalid".to_string(),
        )),
    }
}

fn parse_reconciliation_phase(
    value: &str,
) -> Result<ModuleReconciliationPhase, ModuleStaticDistributionRolloutError> {
    ModuleReconciliationPhase::parse(value).ok_or_else(|| {
        ModuleStaticDistributionRolloutError::Store(
            "module reconciliation assignment phase is invalid".to_string(),
        )
    })
}

fn validate_report(
    command: &ModuleStaticDistributionAssignmentReport,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let health_evidence_valid = command.health_evidence.as_ref().is_none_or(|evidence| {
        valid_reference(&evidence.reference)
            && evidence.reference.len() <= MAX_REFERENCE_BYTES
            && valid_digest(&evidence.digest)
    });
    let failure_valid = command.failure.as_ref().is_none_or(|failure| {
        valid_text(&failure.code, MAX_FAILURE_CODE_BYTES)
            && valid_text(&failure.detail, MAX_FAILURE_DETAIL_BYTES)
    });
    let phase_payload_valid = command
        .phase
        .permits_report_payload(command.health_evidence.is_some(), command.failure.is_some())
        && health_evidence_valid
        && failure_valid;
    if command.claim_id.is_nil()
        || command.rollout_id.is_nil()
        || !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
        || !valid_digest(&command.candidate_artifact_digest)
        || command.distribution_release_id.is_nil()
        || command.distribution_release_revision == 0
        || command.composition_revision == 0
        || !valid_digest(&command.composition_digest)
        || !valid_digest(&command.bundle_root_digest)
        || !valid_digest(&command.role_set_digest)
        || !valid_text(&command.policy_revision, MAX_POLICY_REVISION_BYTES)
        || command.executor_mode != ModuleStaticDistributionExecutorMode::StaticNative
        || !phase_payload_valid
        || !valid_text(&command.agent_id, MAX_AGENT_ID_BYTES)
        || command.idempotency_key.is_nil()
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    Ok(())
}

fn validate_assignment_claim(
    command: &ModuleStaticDistributionAssignmentClaimCommand,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if !valid_text(&command.node_id, MAX_NODE_ID_BYTES)
        || !valid_text(&command.agent_id, MAX_AGENT_ID_BYTES)
    {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    Ok(())
}

fn validate_assignment_heartbeat(
    command: &ModuleStaticDistributionAssignmentHeartbeatCommand,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if command.claim_id.is_nil() || !valid_text(&command.agent_id, MAX_AGENT_ID_BYTES) {
        return Err(ModuleStaticDistributionRolloutError::InvalidCommand);
    }
    Ok(())
}

fn validate_report_identity(
    command: &ModuleStaticDistributionAssignmentReport,
    rollout: &ModuleStaticDistributionRollout,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if command.distribution_release_id != rollout.distribution_release_id
        || command.distribution_release_revision != rollout.distribution_release_revision
        || command.composition_revision != rollout.composition_revision
        || command.composition_digest != rollout.composition_digest
        || command.bundle_root_digest != rollout.bundle_root_digest
        || command.role_set_digest != rollout.role_set_digest
        || command.policy_revision != rollout.policy_revision
        || command.executor_mode != rollout.executor_mode
    {
        return Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch);
    }
    Ok(())
}

fn validate_transition(
    current: ModuleReconciliationPhase,
    next: ModuleReconciliationPhase,
    rollout_status: ModuleStaticDistributionRolloutStatus,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let valid = current.allows_standard_transition_to(next)
        || (current == ModuleReconciliationPhase::Healthy
            && next == ModuleReconciliationPhase::Active
            && rollout_status == ModuleStaticDistributionRolloutStatus::Activating)
        || (current == ModuleReconciliationPhase::Failed
            && next == ModuleReconciliationPhase::Prepared
            && rollout_status == ModuleStaticDistributionRolloutStatus::Degraded);
    if !valid {
        return Err(ModuleStaticDistributionRolloutError::InvalidTransition);
    }
    Ok(())
}

struct RolloutInsert<'a> {
    rollout_id: Uuid,
    predecessor_rollout_id: Option<Uuid>,
    rollout_revision: u64,
    release: &'a ModuleStaticDistributionRelease,
    topology: &'a ModuleStaticDistributionTopologySnapshot,
    command: &'a ModuleStaticDistributionRolloutRequest,
    transition_kind: ModuleStaticDistributionTransitionKind,
}

async fn insert_rollout(
    transaction: &DatabaseTransaction,
    insert: RolloutInsert<'_>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_rollouts
                 (rollout_id, predecessor_rollout_id, distribution_release_id, transition_kind,
                  rollout_revision, distribution_release_revision, release_state_revision_at_request,
                  composition_revision,
                  composition_digest, bundle_reference, bundle_root_digest, role_set_digest, executor_mode,
                  topology_reference, topology_digest, policy_revision, target_assignment_count,
                  status, requested_by, requested_at, status_changed_at)
                 VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, 'static_native', {}, {}, {}, {},
                         'preparing', {}, {}, {})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
                backend.placeholder(8),
                backend.placeholder(9),
                backend.placeholder(10),
                backend.placeholder(11),
                backend.placeholder(12),
                backend.placeholder(13),
                backend.placeholder(14),
                backend.placeholder(15),
                backend.placeholder(16),
                backend.placeholder(17),
                backend.now_sql(),
                backend.now_sql(),
            ),
            vec![
                backend.uuid_value(insert.rollout_id),
                backend.optional_uuid_value(insert.predecessor_rollout_id),
                backend.uuid_value(insert.release.distribution_release_id),
                insert.transition_kind.as_str().into(),
                revision_value(insert.rollout_revision)?,
                revision_value(insert.release.release_revision)?,
                revision_value(insert.command.expected_release_state_revision)?,
                revision_value(insert.release.composition_revision)?,
                insert.release.composition_digest.clone().into(),
                insert.release.evidence.bundle_reference.clone().into(),
                insert.release.evidence.bundle_root_digest.clone().into(),
                insert.release.evidence.role_set_digest.clone().into(),
                insert.topology.topology_reference.clone().into(),
                insert.topology.topology_digest.clone().into(),
                insert.command.policy_revision.clone().into(),
                i64::try_from(insert.topology.assignments.len())
                    .map_err(|_| ModuleStaticDistributionRolloutError::InvalidTopology)?
                    .into(),
                backend.uuid_value(insert.command.context.actor_id),
            ],
        ))
        .await
        .map_err(store_error)?;
    Ok(())
}

async fn insert_rollout_assignments(
    transaction: &DatabaseTransaction,
    rollout_id: Uuid,
    assignments: &[ModuleStaticDistributionAssignment],
    predecessor: Option<&ModuleStaticDistributionRollout>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    for (ordinal, assignment) in assignments.iter().enumerate() {
        let predecessor_artifact_digest = predecessor
            .and_then(|rollout| {
                rollout.assignments.iter().find(|candidate| {
                    candidate.node_id == assignment.node_id && candidate.role == assignment.role
                })
            })
            .map(|candidate| candidate.candidate_artifact_digest.clone());
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_static_distribution_rollout_assignments
                     (rollout_id, node_id, role, candidate_artifact_digest,
                      predecessor_artifact_digest, ordinal, observation_revision, phase)
                     VALUES ({}, {}, {}, {}, {}, {}, 0, 'pending')",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                    backend.placeholder(6),
                ),
                vec![
                    backend.uuid_value(rollout_id),
                    assignment.node_id.clone().into(),
                    assignment.role.as_str().to_string().into(),
                    assignment.candidate_artifact_digest.clone().into(),
                    predecessor_artifact_digest.into(),
                    i64::try_from(ordinal)
                        .map_err(|_| ModuleStaticDistributionRolloutError::InvalidTopology)?
                        .into(),
                ],
            ))
            .await
            .map_err(store_error)?;
    }
    Ok(())
}

async fn update_rollout_assignment(
    transaction: &DatabaseTransaction,
    command: &ModuleStaticDistributionAssignmentReport,
    observation_revision: u64,
    report_digest: &str,
    now: &DateTime<Utc>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let health_reference = command
        .health_evidence
        .as_ref()
        .map(|evidence| evidence.reference.clone());
    let health_digest = command
        .health_evidence
        .as_ref()
        .map(|evidence| evidence.digest.clone());
    let failure_code = command.failure.as_ref().map(|failure| failure.code.clone());
    let failure_detail = command
        .failure
        .as_ref()
        .map(|failure| failure.detail.clone());
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_rollout_assignments
                 SET observation_revision = {}, phase = {}, observed_release_id = {},
                     observed_release_revision = {}, observed_composition_revision = {},
                     observed_composition_digest = {}, observed_bundle_root_digest = {},
                     observed_role_set_digest = {},
                     observed_policy_revision = {}, observed_executor_mode = 'static_native',
                     health_evidence_reference = {}, health_evidence_digest = {},
                     failure_code = {}, failure_detail = {}, reported_by = {},
                     last_report_digest = {}, first_reported_at = COALESCE(first_reported_at, {}),
                     last_reported_at = {}, active_claim_id = NULL, claimed_by_agent = NULL,
                     claim_expires_at = NULL
                 WHERE rollout_id = {} AND node_id = {} AND role = {} AND observation_revision = {}
                   AND active_claim_id = {} AND claimed_by_agent = {}
                   AND {} AND claim_expires_at > {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
                backend.placeholder(8),
                backend.placeholder(9),
                backend.placeholder(10),
                backend.placeholder(11),
                backend.placeholder(12),
                backend.placeholder(13),
                backend.placeholder(14),
                backend.placeholder(15),
                backend.placeholder(16),
                backend.placeholder(17),
                backend.placeholder(18),
                backend.placeholder(19),
                backend.placeholder(20),
                backend.placeholder(21),
                backend.placeholder(22),
                backend.placeholder(23),
                rollout_lease_timestamp_is_canonical_sql(backend),
                rollout_lease_now_sql(backend),
            ),
            vec![
                revision_value(observation_revision)?,
                command.phase.as_str().into(),
                backend.uuid_value(command.distribution_release_id),
                revision_value(command.distribution_release_revision)?,
                revision_value(command.composition_revision)?,
                command.composition_digest.clone().into(),
                command.bundle_root_digest.clone().into(),
                command.role_set_digest.clone().into(),
                command.policy_revision.clone().into(),
                health_reference.into(),
                health_digest.into(),
                failure_code.into(),
                failure_detail.into(),
                command.agent_id.clone().into(),
                report_digest.to_owned().into(),
                backend.datetime_value(*now),
                backend.datetime_value(*now),
                backend.uuid_value(command.rollout_id),
                command.node_id.clone().into(),
                command.role.as_str().to_string().into(),
                revision_value(command.expected_observation_revision)?,
                backend.uuid_value(command.claim_id),
                command.agent_id.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    Ok(())
}

/// Status-aware release identity check for agent claim/report flows.
///
/// Before convergence the rollout is pinned to the frozen request-time
/// snapshot: the target release must still be admitted at the exact
/// release-state revision the request observed. Convergence commits that
/// same release as the active head and advances the release state, so
/// after convergence (including the recoverable degraded state) the
/// identity anchor is the active head itself: the rollout's release must
/// be the currently active one. Requiring the frozen snapshot after
/// convergence would make every post-convergence drift observation stale.
fn rollout_release_identity_valid(
    rollout: &ModuleStaticDistributionRollout,
    release_state: &ModuleStaticDistributionReleaseState,
    current_release: &ModuleStaticDistributionRelease,
    recovery_source_release: Option<&ModuleStaticDistributionRelease>,
) -> bool {
    if !release_matches_rollout(current_release, rollout) {
        return false;
    }
    if matches!(
        rollout.status,
        ModuleStaticDistributionRolloutStatus::Converged
            | ModuleStaticDistributionRolloutStatus::Degraded
    ) || (rollout.status == ModuleStaticDistributionRolloutStatus::Activating
        && release_state.revision > rollout.release_state_revision_at_request
        && release_state.active_release_id == Some(rollout.distribution_release_id))
    {
        return current_release.status == ModuleStaticDistributionReleaseStatus::Active
            && release_state.active_release_id == Some(rollout.distribution_release_id);
    }
    match rollout.transition_kind {
        ModuleStaticDistributionTransitionKind::Update => {
            current_release.status == ModuleStaticDistributionReleaseStatus::Admitted
                && release_state.revision == rollout.release_state_revision_at_request
        }
        ModuleStaticDistributionTransitionKind::Recovery => {
            let Some(source_release) = recovery_source_release else {
                return false;
            };
            release_state.revision == rollout.release_state_revision_at_request
                && ((current_release.status == ModuleStaticDistributionReleaseStatus::Superseded
                    && source_release.status == ModuleStaticDistributionReleaseStatus::Active
                    && release_state.active_release_id
                        == Some(source_release.distribution_release_id))
                    || (current_release.status == ModuleStaticDistributionReleaseStatus::Active
                        && source_release.status
                            == ModuleStaticDistributionReleaseStatus::Admitted
                        && release_state.active_release_id
                            == Some(rollout.distribution_release_id)))
        }
    }
}

async fn validate_rollout_release_identity(
    transaction: &DatabaseTransaction,
    rollout: &ModuleStaticDistributionRollout,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let release_state = load_release_state(transaction, true)
        .await
        .map_err(release_error)?;
    let current_release = load_release_record(transaction, rollout.distribution_release_id, true)
        .await
        .map_err(release_error)?;
    let recovery_source_release =
        if rollout.transition_kind == ModuleStaticDistributionTransitionKind::Recovery {
            let predecessor_rollout_id = rollout
                .predecessor_rollout_id
                .ok_or(ModuleStaticDistributionRolloutError::RecoveryUnavailable)?;
            let source_release_id = load_rollout(transaction, predecessor_rollout_id, false)
                .await?
                .distribution_release_id;
            Some(
                load_release_record(transaction, source_release_id, true)
                    .await
                    .map_err(release_error)?,
            )
        } else {
            None
        };
    if rollout.transition_kind == ModuleStaticDistributionTransitionKind::Recovery
        && release_state.revision == rollout.release_state_revision_at_request
        && matches!(
            rollout.status,
            ModuleStaticDistributionRolloutStatus::Preparing
                | ModuleStaticDistributionRolloutStatus::Activating
        )
    {
        validate_recovery_lineage(transaction, rollout).await?;
    }
    if !rollout_release_identity_valid(
        rollout,
        &release_state,
        &current_release,
        recovery_source_release.as_ref(),
    ) {
        return Err(ModuleStaticDistributionRolloutError::StaleRollout);
    }
    Ok(())
}

/// Resolve only the currently observed, still-active native predecessor.
///
/// No call to this helper creates or reclaims a lease. The caller holds both
/// head locks and still needs the exact, unexpired assignment claim.
async fn retained_native_predecessor(
    transaction: &DatabaseTransaction,
    scope: ClaimScope,
    state: &ModuleDesiredObservedState,
    desired: &ModuleStaticDistributionRollout,
) -> Result<Option<ModuleStaticDistributionRollout>, ModuleStaticDistributionRolloutError> {
    let Some(observed_id) = state
        .observed_id
        .filter(|id| *id != desired.rollout_id && desired.predecessor_rollout_id == Some(*id))
    else {
        return Ok(None);
    };
    if !matches!(scope, ClaimScope::Native) {
        return Ok(None);
    }
    let old = load_rollout(transaction, observed_id, true).await?;
    if !is_staging_native_replacement(desired, &old) {
        return Ok(None);
    }
    if native_drain::native_predecessor_drain_recorded(transaction, desired.rollout_id).await? {
        return Ok(None);
    }
    validate_rollout_release_identity(transaction, &old).await?;
    Ok(Some(old))
}

fn is_staging_native_replacement(
    desired: &ModuleStaticDistributionRollout,
    old: &ModuleStaticDistributionRollout,
) -> bool {
    let ([candidate], [predecessor]) = (desired.assignments.as_slice(), old.assignments.as_slice())
    else {
        return false;
    };
    // A failure at observation 1 can only follow Pending. Once a rollout
    // moves beyond byte preparation, it must not silently renew the old
    // lease again (including following a later activation failure).
    let staging = matches!(
        (
            desired.status,
            candidate.phase,
            candidate.observation_revision
        ),
        (
            ModuleStaticDistributionRolloutStatus::Preparing,
            ModuleReconciliationPhase::Pending,
            0
        ) | (
            ModuleStaticDistributionRolloutStatus::Preparing,
            ModuleReconciliationPhase::Prepared,
            1
        ) | (
            ModuleStaticDistributionRolloutStatus::Failed,
            ModuleReconciliationPhase::Failed,
            1
        )
    );
    staging
        && desired.transition_kind == ModuleStaticDistributionTransitionKind::Update
        && old.status == ModuleStaticDistributionRolloutStatus::Converged
        && matches!(ClaimScope::Native.for_rollout(old), ClaimScope::Native)
        && candidate.role == ModuleStaticDistributionRole::Monolith
        && predecessor.role == candidate.role
        && predecessor.phase == ModuleReconciliationPhase::Active
        && predecessor.node_id == candidate.node_id
        && candidate.predecessor_artifact_digest.as_deref()
            == Some(predecessor.candidate_artifact_digest.as_str())
}

fn rollout_work_identity(
    rollout: &ModuleStaticDistributionRollout,
) -> ModuleStaticDistributionRolloutWorkIdentity {
    ModuleStaticDistributionRolloutWorkIdentity {
        rollout_id: rollout.rollout_id,
        predecessor_rollout_id: rollout.predecessor_rollout_id,
        rollout_revision: rollout.rollout_revision,
        status: rollout.status,
        distribution_release_id: rollout.distribution_release_id,
        distribution_release_revision: rollout.distribution_release_revision,
        composition_revision: rollout.composition_revision,
        composition_digest: rollout.composition_digest.clone(),
        bundle_reference: rollout.bundle_reference.clone(),
        bundle_root_digest: rollout.bundle_root_digest.clone(),
        role_set_digest: rollout.role_set_digest.clone(),
        policy_revision: rollout.policy_revision.clone(),
        executor_mode: rollout.executor_mode,
    }
}

async fn update_rollout_status(
    transaction: &DatabaseTransaction,
    rollout_id: Uuid,
    expected_status: ModuleStaticDistributionRolloutStatus,
    next_status: ModuleStaticDistributionRolloutStatus,
    failure: Option<&ModuleReconciliationFailure>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let (converged_at, failed_at) = match next_status {
        ModuleStaticDistributionRolloutStatus::Converged => {
            (backend.now_sql().to_string(), "NULL".to_string())
        }
        ModuleStaticDistributionRolloutStatus::Failed
        | ModuleStaticDistributionRolloutStatus::Degraded => {
            ("NULL".to_string(), backend.now_sql().to_string())
        }
        _ => ("NULL".to_string(), "NULL".to_string()),
    };
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_rollouts
                 SET status = {}, status_changed_at = {}, converged_at = {converged_at},
                     failed_at = {failed_at}, failure_code = {}, failure_detail = {}
                 WHERE rollout_id = {} AND status = {}",
                backend.placeholder(1),
                backend.now_sql(),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
            ),
            vec![
                next_status.as_str().into(),
                failure.map(|failure| failure.code.clone()).into(),
                failure.map(|failure| failure.detail.clone()).into(),
                backend.uuid_value(rollout_id),
                expected_status.as_str().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionRolloutError::StaleRollout);
    }
    Ok(())
}

async fn supersede_rollout(
    transaction: &DatabaseTransaction,
    rollout_id: Uuid,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_rollouts
                 SET status = 'superseded', status_changed_at = {}
                 WHERE rollout_id = {} AND status = 'converged'",
                backend.now_sql(),
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(rollout_id)],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionRolloutError::StaleRollout);
    }
    Ok(())
}

async fn load_phase_counts(
    connection: &impl ConnectionTrait,
    rollout_id: Uuid,
) -> Result<PhaseCounts, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let rows = connection
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT phase, COUNT(*) AS count
                 FROM module_static_distribution_rollout_assignments
                 WHERE rollout_id = {} GROUP BY phase",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(rollout_id)],
        ))
        .await
        .map_err(store_error)?;
    let mut counts = PhaseCounts::default();
    for row in rows {
        let phase: String = row.try_get("", "phase").map_err(store_error)?;
        let count: i64 = row.try_get("", "count").map_err(store_error)?;
        let count = usize::try_from(count).map_err(|_| {
            ModuleStaticDistributionRolloutError::Store(
                "static distribution assignment count is invalid".to_string(),
            )
        })?;
        match parse_reconciliation_phase(&phase)? {
            ModuleReconciliationPhase::Pending => counts.pending = count,
            ModuleReconciliationPhase::Prepared => counts.prepared = count,
            ModuleReconciliationPhase::Healthy => counts.healthy = count,
            ModuleReconciliationPhase::Active => counts.active = count,
            ModuleReconciliationPhase::Failed => counts.failed = count,
        }
    }
    Ok(counts)
}

async fn load_rollout_state<C: ConnectionTrait>(
    connection: &C,
    lock_row: bool,
) -> Result<ModuleDesiredObservedState, ModuleStaticDistributionRolloutError> {
    read_rollout_state(connection, if lock_row { " FOR UPDATE" } else { "" }).await
}

async fn read_rollout_state<C: ConnectionTrait>(
    connection: &C,
    postgres_lock: &str,
) -> Result<ModuleDesiredObservedState, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let lock = if backend == SupportedBackend::Postgres {
        postgres_lock
    } else {
        ""
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT revision, desired_rollout_id, observed_rollout_id
                 FROM module_static_distribution_rollout_state
                 WHERE state_id = {}{lock}",
                backend.placeholder(1),
            ),
            vec![ROLLOUT_STATE_ID.into()],
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| {
            ModuleStaticDistributionRolloutError::Store(
                "static distribution rollout state is unavailable".to_string(),
            )
        })?;
    Ok(ModuleDesiredObservedState {
        revision: revision_from_row(&row, "revision", true)?,
        desired_id: optional_uuid_from_row(&row, "desired_rollout_id", backend)?,
        observed_id: optional_uuid_from_row(&row, "observed_rollout_id", backend)?,
    })
}

/// Check the durable head before starting a new settings command. A terminal
/// receipt replay never needs this admission. The revision also fences commands
/// that start before a rollout and reach persistence after it has converged.
pub(crate) async fn settings_write_revision<C: ConnectionTrait>(
    connection: &C,
) -> Result<u64, crate::settings_transition_fence::SettingsTransitionFenceError> {
    let state = load_rollout_state(connection, false)
        .await
        .map_err(settings_fence_store_error)?;
    ensure_settings_head_is_stable(connection, &state).await?;
    Ok(state.revision)
}

pub(crate) async fn settings_rollout_revision<C: ConnectionTrait>(
    connection: &C,
) -> Result<u64, crate::settings_transition_fence::SettingsTransitionFenceError> {
    load_rollout_state(connection, false)
        .await
        .map(|state| state.revision)
        .map_err(settings_fence_store_error)
}

/// Keep the same row that rollout requests, recovery, and observation update
/// locked until the settings or lifecycle transaction commits. On PostgreSQL
/// unrelated tenant writers can share the lock. SQLite reserves its writer.
pub(crate) async fn check_settings_write(
    transaction: &DatabaseTransaction,
    expected_revision: Option<u64>,
) -> Result<(), crate::settings_transition_fence::SettingsTransitionFenceError> {
    use crate::settings_transition_fence::SettingsTransitionFenceError;
    if transaction.get_database_backend() == sea_orm::DbBackend::Sqlite {
        transaction.execute_unprepared(
            "UPDATE module_static_distribution_rollout_state SET revision = revision WHERE state_id = 'current'",
        ).await.map_err(settings_fence_store_error)?;
    }
    let state = read_rollout_state(transaction, " FOR SHARE")
        .await
        .map_err(settings_fence_store_error)?;
    if expected_revision.is_some_and(|expected| expected != state.revision) {
        return Err(SettingsTransitionFenceError::DistributionRolloutInProgress);
    }
    ensure_settings_head_is_stable(transaction, &state).await
}

async fn ensure_settings_head_is_stable<C: ConnectionTrait>(
    connection: &C,
    state: &ModuleDesiredObservedState,
) -> Result<(), crate::settings_transition_fence::SettingsTransitionFenceError> {
    use crate::settings_transition_fence::SettingsTransitionFenceError;
    if state.revision == 0 && state.desired_id.is_none() && state.observed_id.is_none() {
        return Ok(());
    }
    let Some(observed) = state.observed_id.filter(|id| Some(*id) == state.desired_id) else {
        return Err(SettingsTransitionFenceError::DistributionRolloutInProgress);
    };
    let backend = SupportedBackend::new(connection.get_database_backend())
        .map_err(settings_fence_store_error)?;
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT status FROM module_static_distribution_rollouts WHERE rollout_id = {}",
                backend.placeholder(1)
            ),
            [backend.uuid_value(observed)],
        ))
        .await
        .map_err(settings_fence_store_error)?;
    if let Some(row) = row
        && row
            .try_get::<String>("", "status")
            .map_err(settings_fence_store_error)?
            == "converged"
    {
        return Ok(());
    }
    Err(SettingsTransitionFenceError::DistributionRolloutInProgress)
}

fn settings_fence_store_error(
    error: impl std::fmt::Display,
) -> crate::settings_transition_fence::SettingsTransitionFenceError {
    crate::settings_transition_fence::SettingsTransitionFenceError::Database(error.to_string())
}

async fn ensure_distribution_lifecycle_quiescence(
    transaction: &DatabaseTransaction,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if crate::lifecycle_transition_fence::has_distribution_blocking_claim(transaction)
        .await
        .map_err(store_error)?
    {
        return Err(ModuleStaticDistributionRolloutError::LifecycleHookInProgress);
    }
    Ok(())
}

/// Minimal empty control-plane head for isolated lifecycle and settings fixtures.
#[cfg(test)]
pub(crate) async fn install_unmanaged_rollout_fixture(db: &impl ConnectionTrait) {
    db.execute_unprepared(
        "CREATE TABLE module_static_distribution_rollout_state (\
         state_id TEXT PRIMARY KEY, revision BIGINT NOT NULL, \
         desired_rollout_id TEXT, observed_rollout_id TEXT); \
         INSERT INTO module_static_distribution_rollout_state VALUES ('current', 0, NULL, NULL)",
    )
    .await
    .unwrap();
}

async fn advance_rollout_state(
    transaction: &DatabaseTransaction,
    expected_revision: u64,
    next_revision: u64,
    desired_rollout_id: Option<Uuid>,
    observed_rollout_id: Option<Uuid>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_rollout_state
                 SET revision = {}, desired_rollout_id = {}, observed_rollout_id = {},
                     updated_at = {}
                 WHERE state_id = {} AND revision = {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.now_sql(),
                backend.placeholder(4),
                backend.placeholder(5),
            ),
            vec![
                revision_value(next_revision)?,
                backend.optional_uuid_value(desired_rollout_id),
                backend.optional_uuid_value(observed_rollout_id),
                ROLLOUT_STATE_ID.into(),
                revision_value(expected_revision)?,
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        let current = load_rollout_state(transaction, false).await?;
        return Err(ModuleStaticDistributionRolloutError::RevisionConflict {
            expected: expected_revision,
            current: current.revision,
        });
    }
    Ok(())
}

async fn load_rollout<C: ConnectionTrait>(
    connection: &C,
    rollout_id: Uuid,
    lock_row: bool,
) -> Result<ModuleStaticDistributionRollout, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let lock = if lock_row && backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT rollout_id, predecessor_rollout_id, distribution_release_id, transition_kind,
                        rollout_revision, distribution_release_revision, release_state_revision_at_request,
                        composition_revision,
                        composition_digest, bundle_reference, bundle_root_digest, role_set_digest,
                        executor_mode,
                        topology_reference, topology_digest, policy_revision, target_assignment_count,
                        status, requested_by, failure_code, failure_detail
                 FROM module_static_distribution_rollouts WHERE rollout_id = {}{lock}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(rollout_id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionRolloutError::RolloutNotFound)?;
    let assignment_rows = connection
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT node_id, role, candidate_artifact_digest, predecessor_artifact_digest,
                        ordinal, observation_revision, phase,
                        health_evidence_reference, health_evidence_digest,
                        failure_code, failure_detail, reported_by, last_report_digest,
                        active_claim_id, claimed_by_agent, claim_expires_at
                 FROM module_static_distribution_rollout_assignments
                 WHERE rollout_id = {} ORDER BY ordinal",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(rollout_id)],
        ))
        .await
        .map_err(store_error)?;
    let assignments = assignment_rows
        .iter()
        .map(|row| assignment_from_row(row, backend))
        .collect::<Result<Vec<_>, _>>()?;
    let target_assignment_count = backend
        .int4_from_row(&row, "target_assignment_count")
        .map_err(store_error)?;
    let target_assignment_count = u16::try_from(target_assignment_count).map_err(|_| {
        ModuleStaticDistributionRolloutError::Store(
            "static distribution target-assignment count is invalid".to_string(),
        )
    })?;
    if usize::from(target_assignment_count) != assignments.len() {
        return Err(ModuleStaticDistributionRolloutError::Store(
            "static distribution rollout topology is incomplete".to_string(),
        ));
    }
    let executor_mode: String = row.try_get("", "executor_mode").map_err(store_error)?;
    if executor_mode != "static_native" {
        return Err(ModuleStaticDistributionRolloutError::Store(
            "static distribution rollout executor mode is invalid".to_string(),
        ));
    }
    let failure_code: Option<String> = row.try_get("", "failure_code").map_err(store_error)?;
    let failure_detail: Option<String> = row.try_get("", "failure_detail").map_err(store_error)?;
    let failure = match (failure_code, failure_detail) {
        (Some(code), Some(detail)) => Some(ModuleReconciliationFailure { code, detail }),
        (None, None) => None,
        _ => {
            return Err(ModuleStaticDistributionRolloutError::Store(
                "static distribution rollout failure is incomplete".to_string(),
            ));
        }
    };
    Ok(ModuleStaticDistributionRollout {
        rollout_id: uuid_from_row(&row, "rollout_id", backend).map_err(store_error)?,
        predecessor_rollout_id: optional_uuid_from_row(&row, "predecessor_rollout_id", backend)?,
        distribution_release_id: uuid_from_row(&row, "distribution_release_id", backend)
            .map_err(store_error)?,
        transition_kind: ModuleStaticDistributionTransitionKind::parse(
            &row.try_get::<String>("", "transition_kind")
                .map_err(store_error)?,
        )?,
        rollout_revision: revision_from_row(&row, "rollout_revision", false)?,
        distribution_release_revision: revision_from_row(
            &row,
            "distribution_release_revision",
            false,
        )?,
        release_state_revision_at_request: revision_from_row(
            &row,
            "release_state_revision_at_request",
            false,
        )?,
        composition_revision: revision_from_row(&row, "composition_revision", false)?,
        composition_digest: row.try_get("", "composition_digest").map_err(store_error)?,
        bundle_reference: row.try_get("", "bundle_reference").map_err(store_error)?,
        bundle_root_digest: row.try_get("", "bundle_root_digest").map_err(store_error)?,
        role_set_digest: row.try_get("", "role_set_digest").map_err(store_error)?,
        executor_mode: ModuleStaticDistributionExecutorMode::StaticNative,
        topology_reference: row.try_get("", "topology_reference").map_err(store_error)?,
        topology_digest: row.try_get("", "topology_digest").map_err(store_error)?,
        policy_revision: row.try_get("", "policy_revision").map_err(store_error)?,
        target_assignment_count,
        status: ModuleStaticDistributionRolloutStatus::parse(
            &row.try_get::<String>("", "status").map_err(store_error)?,
        )?,
        requested_by: uuid_from_row(&row, "requested_by", backend).map_err(store_error)?,
        failure,
        assignments,
    })
}

async fn load_rollout_assignment<C: ConnectionTrait>(
    connection: &C,
    rollout_id: Uuid,
    node_id: &str,
    role: ModuleStaticDistributionRole,
    lock_row: bool,
) -> Result<ModuleStaticDistributionRolloutAssignment, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let lock = if lock_row && backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT node_id, role, candidate_artifact_digest, predecessor_artifact_digest,
                        ordinal, observation_revision, phase,
                        health_evidence_reference, health_evidence_digest,
                        failure_code, failure_detail, reported_by, last_report_digest,
                        active_claim_id, claimed_by_agent, claim_expires_at
                 FROM module_static_distribution_rollout_assignments
                 WHERE rollout_id = {} AND node_id = {} AND role = {}{lock}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            vec![
                backend.uuid_value(rollout_id),
                node_id.to_owned().into(),
                role.as_str().to_string().into(),
            ],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleStaticDistributionRolloutError::AssignmentNotFound)?;
    assignment_from_row(&row, backend)
}

// Lease decisions must use the shared database wall clock, not a worker's
// process clock or PostgreSQL's transaction-start NOW().
fn rollout_lease_now_sql(backend: SupportedBackend) -> &'static str {
    backend.lease_now_sql()
}

// Old SQLite writers bound chrono timestamps with variable precision. Lexical
// ordering against the fixed-millisecond clock is unsafe for those rows. Do
// not replay, extend, or reclaim them until operators reconcile their work.
fn rollout_lease_timestamp_is_canonical_sql(backend: SupportedBackend) -> &'static str {
    match backend {
        SupportedBackend::Postgres => "TRUE",
        SupportedBackend::Sqlite => {
            "strftime('%Y-%m-%dT%H:%M:%f+00:00', claim_expires_at) = claim_expires_at"
        }
    }
}

fn rollout_lease_expiry_sql(backend: SupportedBackend) -> String {
    match backend {
        SupportedBackend::Postgres => {
            format!("clock_timestamp() + interval '{ASSIGNMENT_LEASE_SECONDS} seconds'")
        }
        SupportedBackend::Sqlite => format!(
            "strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now', '+{ASSIGNMENT_LEASE_SECONDS} seconds')"
        ),
    }
}

async fn rollout_lease_database_now(
    transaction: &DatabaseTransaction,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let row = transaction
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT {} AS lease_now", rollout_lease_now_sql(backend)),
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| {
            ModuleStaticDistributionRolloutError::Store(
                "database lease clock returned no row".to_string(),
            )
        })?;
    backend
        .datetime_from_row(&row, "lease_now")
        .map_err(store_error)
}

async fn ensure_rollout_lease_live(
    tx: &DatabaseTransaction,
    expires_at: DateTime<Utc>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    if rollout_lease_database_now(tx).await? >= expires_at {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    Ok(())
}

fn replayable_assignment_claim(
    assignment: &ModuleStaticDistributionRolloutAssignment,
    agent_id: &str,
    now: DateTime<Utc>,
) -> Option<(Uuid, DateTime<Utc>)> {
    match (
        assignment.active_claim_id,
        assignment.claimed_by_agent.as_deref(),
        assignment.claim_expires_at,
    ) {
        (Some(claim_id), Some(owner), Some(expires_at))
            if owner == agent_id && expires_at > now =>
        {
            Some((claim_id, expires_at))
        }
        _ => None,
    }
}

/// Locks the next unclaimed (or expired) exact role assignment for one node.
/// Prioritize an exact lease replay, then assignments not yet healthy.
/// Within each phase class, rotate least recently claimed work first so a
/// node with multiple roles cannot starve higher ordinals.
fn claimable_phases(rollout_status: ModuleStaticDistributionRolloutStatus) -> &'static str {
    // A failed assignment may be claimed again only while the rollout is
    // degraded: that fresh lease is what lets the agent re-prepare the
    // assignment (`failed -> prepared`) and drive the rollout back to
    // convergence. Active assignments are claimable so agents can keep
    // observing a converged rollout and report drift.
    if rollout_status == ModuleStaticDistributionRolloutStatus::Degraded {
        "('pending', 'prepared', 'healthy', 'active', 'failed')"
    } else {
        "('pending', 'prepared', 'healthy', 'active')"
    }
}

#[derive(Clone, Copy)]
enum ClaimScope {
    Full,
    Preparation,
    Native,
}

impl ClaimScope {
    fn for_rollout(self, rollout: &ModuleStaticDistributionRollout) -> Self {
        match self {
            // Missing observed head is not proof the older process is gone:
            // health loss can clear it while the previous rollout still exists.
            Self::Native
                if rollout.rollout_revision != 1
                    || rollout.predecessor_rollout_id.is_some()
                    || rollout.transition_kind
                        == ModuleStaticDistributionTransitionKind::Recovery =>
            {
                Self::Preparation
            }
            other => other,
        }
    }

    fn validate_report_transition(
        self,
        from: ModuleReconciliationPhase,
        to: ModuleReconciliationPhase,
        status: ModuleStaticDistributionRolloutStatus,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if matches!(self, Self::Preparation)
            && (!self.permits_rollout(status)
                || !matches!(
                    from,
                    ModuleReconciliationPhase::Pending | ModuleReconciliationPhase::Failed
                )
                || !matches!(
                    to,
                    ModuleReconciliationPhase::Prepared | ModuleReconciliationPhase::Failed
                ))
        {
            return Err(ModuleStaticDistributionRolloutError::InvalidTransition);
        }
        Ok(())
    }

    fn permits_rollout(self, status: ModuleStaticDistributionRolloutStatus) -> bool {
        match self {
            Self::Full | Self::Native => status.is_claimable(),
            Self::Preparation => matches!(
                status,
                ModuleStaticDistributionRolloutStatus::Preparing
                    | ModuleStaticDistributionRolloutStatus::Degraded
            ),
        }
    }

    fn phases(self, status: ModuleStaticDistributionRolloutStatus) -> &'static str {
        match self {
            Self::Full | Self::Native => claimable_phases(status),
            Self::Preparation if status == ModuleStaticDistributionRolloutStatus::Degraded => {
                "('pending', 'failed')"
            }
            Self::Preparation => "('pending')",
        }
    }
}

async fn load_next_assignment_for_node(
    transaction: &DatabaseTransaction,
    rollout_id: Uuid,
    phases: &'static str,
    node_id: &str,
    agent_id: &str,
    now: &DateTime<Utc>,
) -> Result<Option<ModuleStaticDistributionRolloutAssignment>, ModuleStaticDistributionRolloutError>
{
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE SKIP LOCKED"
    } else {
        ""
    };
    let canonical = rollout_lease_timestamp_is_canonical_sql(backend);
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT node_id, role, candidate_artifact_digest, predecessor_artifact_digest,
                        ordinal, observation_revision, phase,
                        health_evidence_reference, health_evidence_digest,
                        failure_code, failure_detail, reported_by, last_report_digest,
                        active_claim_id, claimed_by_agent, claim_expires_at
                 FROM module_static_distribution_rollout_assignments
                 WHERE rollout_id = {} AND node_id = {}
                   AND phase IN {phases}
                   AND (active_claim_id IS NULL OR ({canonical} AND (claim_expires_at <= {}
                        OR (claimed_by_agent = {} AND claim_expires_at > {}))))
                 ORDER BY CASE WHEN claimed_by_agent = {} AND claim_expires_at > {} THEN 0 ELSE 1 END,
                          CASE phase WHEN 'active' THEN 2 WHEN 'healthy' THEN 1 ELSE 0 END,
                          CASE WHEN last_claimed_at IS NULL THEN 0 ELSE 1 END,
                          last_claimed_at, ordinal
                 LIMIT 1{lock}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
            ),
            vec![
                backend.uuid_value(rollout_id),
                node_id.to_owned().into(),
                backend.datetime_value(*now),
                agent_id.to_owned().into(),
                backend.datetime_value(*now),
                agent_id.to_owned().into(),
                backend.datetime_value(*now),
            ],
        ))
        .await
        .map_err(store_error)?;
    row.map(|row| assignment_from_row(&row, backend))
        .transpose()
}

async fn claim_rollout_assignment(
    transaction: &DatabaseTransaction,
    rollout_id: Uuid,
    rollout_status: ModuleStaticDistributionRolloutStatus,
    assignment: &ModuleStaticDistributionRolloutAssignment,
    claim_id: Uuid,
    agent_id: &str,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let phases = claimable_phases(rollout_status);
    let canonical = rollout_lease_timestamp_is_canonical_sql(backend);
    // The caller selected this row FOR UPDATE (or holds a SQLite transaction).
    // Use the wall clock in the update too: a task may be paused after selection.
    let updated = transaction.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "UPDATE module_static_distribution_rollout_assignments \
             SET active_claim_id = {}, claimed_by_agent = {}, claim_expires_at = {}, last_claimed_at = {} \
             WHERE rollout_id = {} AND node_id = {} AND role = {} AND phase IN {phases} \
             AND observation_revision = {} AND (active_claim_id IS NULL OR ({canonical} AND claim_expires_at <= {}))",
            backend.placeholder(1), backend.placeholder(2), rollout_lease_expiry_sql(backend),
            rollout_lease_now_sql(backend), backend.placeholder(3), backend.placeholder(4),
            backend.placeholder(5), backend.placeholder(6), rollout_lease_now_sql(backend),
        ),
        vec![backend.uuid_value(claim_id), agent_id.to_owned().into(), backend.uuid_value(rollout_id),
            assignment.node_id.clone().into(), assignment.role.as_str().to_string().into(),
            revision_value(assignment.observation_revision)?],
    )).await.map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    read_exact_claim_expiry(transaction, rollout_id, claim_id, agent_id).await
}

async fn read_exact_claim_expiry(
    transaction: &DatabaseTransaction,
    rollout_id: Uuid,
    claim_id: Uuid,
    agent_id: &str,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let rows = transaction.query_all_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT claim_expires_at FROM module_static_distribution_rollout_assignments WHERE rollout_id = {} AND active_claim_id = {} AND claimed_by_agent = {} LIMIT 2",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)),
        vec![backend.uuid_value(rollout_id), backend.uuid_value(claim_id), agent_id.to_owned().into()],
    )).await.map_err(store_error)?;
    if rows.len() != 1 {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    backend
        .datetime_from_row(&rows[0], "claim_expires_at")
        .map_err(store_error)
}

#[cfg(test)]
async fn heartbeat_rollout_assignment(
    transaction: &DatabaseTransaction,
    rollout_id: Uuid,
    command: &ModuleStaticDistributionAssignmentHeartbeatCommand,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    heartbeat_rollout_assignment_in_phases(
        transaction,
        rollout_id,
        command,
        claimable_phases(ModuleStaticDistributionRolloutStatus::Degraded),
    )
    .await
}

async fn heartbeat_rollout_assignment_in_phases(
    transaction: &DatabaseTransaction,
    rollout_id: Uuid,
    command: &ModuleStaticDistributionAssignmentHeartbeatCommand,
    phases: &'static str,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let canonical = rollout_lease_timestamp_is_canonical_sql(backend);
    let greatest = match backend {
        SupportedBackend::Postgres => "GREATEST",
        SupportedBackend::Sqlite => "max",
    };
    // Acquire row locks before sampling the wall clock. In particular an
    // UPDATE's WHERE predicate must not be evaluated before a lock wait.
    let rows = transaction
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT active_claim_id FROM module_static_distribution_rollout_assignments \
                 WHERE rollout_id = {} AND active_claim_id = {} AND claimed_by_agent = {} \
                   AND phase IN {phases} LIMIT 2{lock}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3)
            ),
            vec![
                backend.uuid_value(rollout_id),
                backend.uuid_value(command.claim_id),
                command.agent_id.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    if rows.len() != 1 {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_rollout_assignments \
                 SET claim_expires_at = {greatest}(claim_expires_at, {}), last_claimed_at = {greatest}(COALESCE(last_claimed_at, {}), {}) \
                 WHERE rollout_id = {} AND active_claim_id = {} AND claimed_by_agent = {} \
                   AND {canonical} AND claim_expires_at > {}",
                rollout_lease_expiry_sql(backend),
                rollout_lease_now_sql(backend),
                rollout_lease_now_sql(backend),
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                rollout_lease_now_sql(backend)
            ),
            vec![
                backend.uuid_value(rollout_id),
                backend.uuid_value(command.claim_id),
                command.agent_id.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionRolloutError::ClaimConflict);
    }
    read_exact_claim_expiry(transaction, rollout_id, command.claim_id, &command.agent_id).await
}

fn assignment_from_row(
    row: &QueryResult,
    backend: SupportedBackend,
) -> Result<ModuleStaticDistributionRolloutAssignment, ModuleStaticDistributionRolloutError> {
    let ordinal = backend.int4_from_row(row, "ordinal").map_err(store_error)?;
    let health_reference: Option<String> = row
        .try_get("", "health_evidence_reference")
        .map_err(store_error)?;
    let health_digest: Option<String> = row
        .try_get("", "health_evidence_digest")
        .map_err(store_error)?;
    let health_evidence = match (health_reference, health_digest) {
        (Some(reference), Some(digest)) => Some(ModuleReconciliationEvidence { reference, digest }),
        (None, None) => None,
        _ => {
            return Err(ModuleStaticDistributionRolloutError::Store(
                "static distribution assignment health evidence is incomplete".to_string(),
            ));
        }
    };
    let failure_code: Option<String> = row.try_get("", "failure_code").map_err(store_error)?;
    let failure_detail: Option<String> = row.try_get("", "failure_detail").map_err(store_error)?;
    let failure = match (failure_code, failure_detail) {
        (Some(code), Some(detail)) => Some(ModuleReconciliationFailure { code, detail }),
        (None, None) => None,
        _ => {
            return Err(ModuleStaticDistributionRolloutError::Store(
                "static distribution assignment failure is incomplete".to_string(),
            ));
        }
    };
    Ok(ModuleStaticDistributionRolloutAssignment {
        node_id: row.try_get("", "node_id").map_err(store_error)?,
        role: parse_role(&row.try_get::<String>("", "role").map_err(store_error)?)?,
        candidate_artifact_digest: row
            .try_get("", "candidate_artifact_digest")
            .map_err(store_error)?,
        predecessor_artifact_digest: row
            .try_get("", "predecessor_artifact_digest")
            .map_err(store_error)?,
        ordinal: u16::try_from(ordinal).map_err(|_| {
            ModuleStaticDistributionRolloutError::Store(
                "static distribution assignment ordinal is invalid".to_string(),
            )
        })?,
        observation_revision: revision_from_row(row, "observation_revision", true)?,
        phase: parse_reconciliation_phase(
            &row.try_get::<String>("", "phase").map_err(store_error)?,
        )?,
        health_evidence,
        failure,
        reported_by: row.try_get("", "reported_by").map_err(store_error)?,
        last_report_digest: row.try_get("", "last_report_digest").map_err(store_error)?,
        active_claim_id: optional_uuid_from_row(row, "active_claim_id", backend)?,
        claimed_by_agent: row.try_get("", "claimed_by_agent").map_err(store_error)?,
        claim_expires_at: backend
            .optional_datetime_from_row(row, "claim_expires_at")
            .map_err(store_error)?,
    })
}

async fn reserve_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    operation_kind: &str,
    request_digest: &str,
    principal_id: &str,
    context: Option<&ModuleCommandContext>,
) -> Result<Option<OperationRecord>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let inserted = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_static_distribution_rollout_operations
                 (idempotency_key, operation_kind, request_digest, principal_id, trace_id, correlation_id, created_at)
                 VALUES ({}, {}, {}, {}, {}, {}, {}) ON CONFLICT (idempotency_key) DO NOTHING",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.now_sql(),
            ),
            vec![
                backend.uuid_value(idempotency_key),
                operation_kind.to_owned().into(),
                request_digest.to_owned().into(),
                principal_id.to_owned().into(),
                context.map(|value| value.trace_id.clone()).into(),
                backend.optional_uuid_value(context.map(|value| value.correlation_id)),
            ],
        ))
        .await
        .map_err(store_error)?;
    if inserted.rows_affected() == 1 {
        return Ok(None);
    }
    load_operation(
        transaction,
        idempotency_key,
        operation_kind,
        request_digest,
        principal_id,
        context,
    )
    .await
}

async fn load_operation<C: ConnectionTrait>(
    connection: &C,
    idempotency_key: Uuid,
    operation_kind: &str,
    request_digest: &str,
    principal_id: &str,
    context: Option<&ModuleCommandContext>,
) -> Result<Option<OperationRecord>, ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let Some(row) = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT operation_kind, request_digest, principal_id, trace_id, correlation_id, rollout_id,
                        rollout_revision, rollout_state_revision, rollout_status,
                        node_id, role, observation_revision, assignment_phase,
                        (completed_at IS NOT NULL) AS completed
                 FROM module_static_distribution_rollout_operations
                 WHERE idempotency_key = {}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(idempotency_key)],
        ))
        .await
        .map_err(store_error)?
    else {
        return Ok(None);
    };
    let record = OperationRecord {
        operation_kind: row.try_get("", "operation_kind").map_err(store_error)?,
        request_digest: row.try_get("", "request_digest").map_err(store_error)?,
        principal_id: row.try_get("", "principal_id").map_err(store_error)?,
        correlation_id: optional_uuid_from_row(&row, "correlation_id", backend)?,
        rollout_id: optional_uuid_from_row(&row, "rollout_id", backend)?,
        rollout_revision: optional_revision_from_row(&row, "rollout_revision")?,
        rollout_state_revision: optional_revision_from_row(&row, "rollout_state_revision")?,
        rollout_status: row
            .try_get::<Option<String>>("", "rollout_status")
            .map_err(store_error)?
            .as_deref()
            .map(ModuleStaticDistributionRolloutStatus::parse)
            .transpose()?,
        node_id: row.try_get("", "node_id").map_err(store_error)?,
        role: row
            .try_get::<Option<String>>("", "role")
            .map_err(store_error)?
            .as_deref()
            .map(parse_role)
            .transpose()?,
        observation_revision: optional_revision_from_row(&row, "observation_revision")?,
        assignment_phase: row
            .try_get::<Option<String>>("", "assignment_phase")
            .map_err(store_error)?
            .as_deref()
            .map(parse_reconciliation_phase)
            .transpose()?,
        completed: backend
            .bool_from_row(&row, "completed")
            .map_err(store_error)?,
    };
    if record.operation_kind != operation_kind
        || record.request_digest != request_digest
        || record.principal_id != principal_id
        || record.correlation_id != context.map(|context| context.correlation_id)
        || row
            .try_get::<Option<String>>("", "trace_id")
            .map_err(store_error)?
            .as_deref()
            != context.map(|context| context.trace_id.as_str())
    {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(Some(record))
}

async fn complete_request_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    receipt: &ModuleStaticDistributionRolloutReceipt,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    complete_operation(
        transaction,
        CompleteRolloutOperationParams {
            idempotency_key,
            rollout_id: receipt.rollout_id,
            rollout_revision: receipt.rollout_revision,
            rollout_state_revision: receipt.rollout_state_revision,
            rollout_status: receipt.status,
            node_id: None,
            role: None,
            observation_revision: None,
            assignment_phase: None,
        },
    )
    .await
}

async fn complete_report_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    receipt: &ModuleStaticDistributionAssignmentReportReceipt,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    complete_operation(
        transaction,
        CompleteRolloutOperationParams {
            idempotency_key,
            rollout_id: receipt.rollout_id,
            rollout_revision: receipt.rollout_revision,
            rollout_state_revision: receipt.rollout_state_revision,
            rollout_status: receipt.rollout_status,
            node_id: Some(&receipt.node_id),
            role: Some(receipt.role),
            observation_revision: Some(receipt.observation_revision),
            assignment_phase: Some(receipt.phase),
        },
    )
    .await
}

struct CompleteRolloutOperationParams<'a> {
    idempotency_key: Uuid,
    rollout_id: Uuid,
    rollout_revision: u64,
    rollout_state_revision: u64,
    rollout_status: ModuleStaticDistributionRolloutStatus,
    node_id: Option<&'a str>,
    role: Option<ModuleStaticDistributionRole>,
    observation_revision: Option<u64>,
    assignment_phase: Option<ModuleReconciliationPhase>,
}

async fn complete_operation(
    transaction: &DatabaseTransaction,
    params: CompleteRolloutOperationParams<'_>,
) -> Result<(), ModuleStaticDistributionRolloutError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_static_distribution_rollout_operations
                 SET rollout_id = {}, rollout_revision = {}, rollout_state_revision = {},
                     rollout_status = {}, node_id = {}, role = {}, observation_revision = {},
                     assignment_phase = {}, completed_at = {}
                 WHERE idempotency_key = {} AND completed_at IS NULL",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
                backend.placeholder(8),
                backend.now_sql(),
                backend.placeholder(9),
            ),
            vec![
                backend.uuid_value(params.rollout_id),
                revision_value(params.rollout_revision)?,
                revision_value(params.rollout_state_revision)?,
                params.rollout_status.as_str().into(),
                params.node_id.map(str::to_owned).into(),
                params.role.map(|value| value.as_str().to_string()).into(),
                optional_revision_value(params.observation_revision)?,
                params
                    .assignment_phase
                    .map(|phase| phase.as_str().to_string())
                    .into(),
                backend.uuid_value(params.idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(())
}

fn replay_request(
    operation: &OperationRecord,
    operation_kind: &str,
) -> Result<ModuleStaticDistributionRolloutReceipt, ModuleStaticDistributionRolloutError> {
    if !operation.completed
        || operation.operation_kind != operation_kind
        || operation.node_id.is_some()
        || operation.role.is_some()
        || operation.observation_revision.is_some()
        || operation.assignment_phase.is_some()
    {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(ModuleStaticDistributionRolloutReceipt {
        rollout_id: operation
            .rollout_id
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        rollout_revision: operation
            .rollout_revision
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        rollout_state_revision: operation
            .rollout_state_revision
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        status: operation
            .rollout_status
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        created: false,
    })
}

fn replay_report(
    operation: &OperationRecord,
) -> Result<ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionRolloutError> {
    if !operation.completed || operation.operation_kind != "report" {
        return Err(ModuleStaticDistributionRolloutError::IdempotencyConflict);
    }
    Ok(ModuleStaticDistributionAssignmentReportReceipt {
        rollout_id: operation
            .rollout_id
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        rollout_revision: operation
            .rollout_revision
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        rollout_state_revision: operation
            .rollout_state_revision
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        rollout_status: operation
            .rollout_status
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        node_id: operation
            .node_id
            .clone()
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        role: operation
            .role
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        observation_revision: operation
            .observation_revision
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        phase: operation
            .assignment_phase
            .ok_or(ModuleStaticDistributionRolloutError::IdempotencyConflict)?,
        created: false,
    })
}

fn valid_text(value: &str, maximum_bytes: usize) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= maximum_bytes
        && !value.chars().any(char::is_control)
}

fn optional_uuid_from_row(
    row: &QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<Option<Uuid>, ModuleStaticDistributionRolloutError> {
    backend
        .optional_uuid_from_row(row, column)
        .map_err(store_error)
}

fn revision_value(value: u64) -> Result<sea_orm::Value, ModuleStaticDistributionRolloutError> {
    i64::try_from(value)
        .map(Into::into)
        .map_err(|_| ModuleStaticDistributionRolloutError::RevisionOverflow)
}

fn optional_revision_value(
    value: Option<u64>,
) -> Result<sea_orm::Value, ModuleStaticDistributionRolloutError> {
    match value {
        Some(value) => revision_value(value),
        None => Ok(sea_orm::Value::BigInt(None)),
    }
}

fn revision_from_row(
    row: &QueryResult,
    column: &str,
    allow_zero: bool,
) -> Result<u64, ModuleStaticDistributionRolloutError> {
    let value: i64 = row.try_get("", column).map_err(store_error)?;
    if value < 0 || (!allow_zero && value == 0) {
        return Err(ModuleStaticDistributionRolloutError::Store(format!(
            "static distribution rollout revision `{column}` is invalid"
        )));
    }
    u64::try_from(value).map_err(|_| ModuleStaticDistributionRolloutError::RevisionOverflow)
}

fn optional_revision_from_row(
    row: &QueryResult,
    column: &str,
) -> Result<Option<u64>, ModuleStaticDistributionRolloutError> {
    row.try_get::<Option<i64>>("", column)
        .map_err(store_error)?
        .map(|value| {
            if value <= 0 {
                Err(ModuleStaticDistributionRolloutError::Store(format!(
                    "static distribution rollout revision `{column}` is invalid"
                )))
            } else {
                u64::try_from(value)
                    .map_err(|_| ModuleStaticDistributionRolloutError::RevisionOverflow)
            }
        })
        .transpose()
}

fn promotion_error(error: impl std::fmt::Display) -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::Store(error.to_string())
}

fn release_error(error: impl std::fmt::Display) -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::Store(error.to_string())
}

fn store_error(error: impl std::fmt::Display) -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::Store(error.to_string())
}

#[cfg(test)]
mod tests {
    mod recovery_serving;
    mod stock_activation;

    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use chrono::Utc;
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait};
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    use crate::{
        ModuleStaticDistributionBuildEvidence, ModuleStaticDistributionRelease,
        ModuleStaticDistributionReleaseAdmission,
    };

    use super::{
        ControlPlaneInfrastructure, ModuleReconciliationPhase, ModuleStaticDistributionAssignment,
        ModuleStaticDistributionAssignmentClaimCommand,
        ModuleStaticDistributionAssignmentHeartbeatCommand,
        ModuleStaticDistributionAssignmentReport, ModuleStaticDistributionRollout,
        ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutRequest,
        ModuleStaticDistributionRolloutStatus, ModuleStaticDistributionTransitionKind,
        module_static_distribution_topology_digest, revoke_rollouts_for_release,
        rollout_release_identity_valid, validate_assignment_claim, validate_assignment_heartbeat,
        validate_report, validate_request,
    };
    use crate::{
        ModuleCommandContext, ModuleStaticDistributionExecutorMode,
        ModuleStaticDistributionReleaseState, ModuleStaticDistributionReleaseStatus,
        ModuleStaticDistributionRole,
    };
    use uuid::Uuid;

    #[derive(Clone, Default)]
    struct CapturingEventWriter(Arc<Mutex<Vec<rustok_events::EventEnvelope>>>);

    #[async_trait]
    impl rustok_outbox::TransactionalEventWriter for CapturingEventWriter {
        async fn write_event(
            &self,
            _transaction: &sea_orm::DatabaseTransaction,
            envelope: rustok_events::EventEnvelope,
        ) -> rustok_core::Result<()> {
            self.0
                .lock()
                .expect("capturing event writer lock")
                .push(envelope);
            Ok(())
        }
    }

    #[tokio::test]
    async fn sqlite_rollout_lease_reclaims_expired_same_agent_and_fences_old_work() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_static_distribution_rollout_assignments (\
             rollout_id TEXT NOT NULL, node_id TEXT NOT NULL, role TEXT NOT NULL, \
             candidate_artifact_digest TEXT NOT NULL, predecessor_artifact_digest TEXT, ordinal INTEGER NOT NULL, \
             observation_revision INTEGER NOT NULL, phase TEXT NOT NULL, \
             health_evidence_reference TEXT, health_evidence_digest TEXT, failure_code TEXT, failure_detail TEXT, \
             reported_by TEXT, last_report_digest TEXT, active_claim_id TEXT, claimed_by_agent TEXT, \
             claim_expires_at TEXT, last_claimed_at TEXT, observed_release_id TEXT, observed_release_revision INTEGER, \
             observed_composition_revision INTEGER, observed_composition_digest TEXT, observed_bundle_root_digest TEXT, \
             observed_role_set_digest TEXT, observed_policy_revision TEXT, observed_executor_mode TEXT, \
             first_reported_at TEXT, last_reported_at TEXT, PRIMARY KEY (rollout_id,node_id,role))",
        ).await.unwrap();
        let rollout = Uuid::new_v4();
        let expired = Uuid::new_v4();
        let fresh = Uuid::new_v4();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO module_static_distribution_rollout_assignments \
             (rollout_id,node_id,role,candidate_artifact_digest,ordinal,observation_revision,phase,active_claim_id,claimed_by_agent,claim_expires_at) \
             VALUES (?1,'node-a','api',?2,0,0,'pending',?3,'agent-a','2000-01-01T00:00:00.000+00:00')",
            vec![rollout.to_string().into(), digest('a').into(), expired.to_string().into()],
        )).await.unwrap();
        let tx = db.begin().await.unwrap();
        let now = super::rollout_lease_database_now(&tx).await.unwrap();
        let assignment = super::load_next_assignment_for_node(
            &tx,
            rollout,
            super::claimable_phases(ModuleStaticDistributionRolloutStatus::Preparing),
            "node-a",
            "agent-a",
            &now,
        )
        .await
        .unwrap()
        .unwrap();
        assert!(super::replayable_assignment_claim(&assignment, "agent-a", now).is_none());
        let expiry = super::claim_rollout_assignment(
            &tx,
            rollout,
            ModuleStaticDistributionRolloutStatus::Preparing,
            &assignment,
            fresh,
            "agent-a",
        )
        .await
        .unwrap();
        assert!(expiry > now);
        let renewed = super::heartbeat_rollout_assignment(
            &tx,
            rollout,
            &ModuleStaticDistributionAssignmentHeartbeatCommand {
                claim_id: fresh,
                agent_id: "agent-a".into(),
            },
        )
        .await
        .unwrap();
        assert!(renewed >= expiry);
        let heartbeat = ModuleStaticDistributionAssignmentHeartbeatCommand {
            claim_id: fresh,
            agent_id: "agent-a".into(),
        };
        let preparation_phases =
            super::ClaimScope::Preparation.phases(ModuleStaticDistributionRolloutStatus::Preparing);
        let preparation_expiry = super::heartbeat_rollout_assignment_in_phases(
            &tx,
            rollout,
            &heartbeat,
            preparation_phases,
        )
        .await
        .unwrap();
        assert!(preparation_expiry >= renewed);
        tx.execute_unprepared(
            "UPDATE module_static_distribution_rollout_assignments SET phase = 'prepared'",
        )
        .await
        .unwrap();
        assert!(matches!(
            super::heartbeat_rollout_assignment_in_phases(
                &tx,
                rollout,
                &heartbeat,
                preparation_phases,
            )
            .await,
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        ));
        tx.execute_unprepared(
            "UPDATE module_static_distribution_rollout_assignments SET phase = 'pending'",
        )
        .await
        .unwrap();
        assert!(matches!(
            super::heartbeat_rollout_assignment(
                &tx,
                rollout,
                &ModuleStaticDistributionAssignmentHeartbeatCommand {
                    claim_id: expired,
                    agent_id: "agent-a".into()
                }
            )
            .await,
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        ));
        assert!(matches!(
            super::heartbeat_rollout_assignment(
                &tx,
                rollout,
                &ModuleStaticDistributionAssignmentHeartbeatCommand {
                    claim_id: fresh,
                    agent_id: "other".into()
                }
            )
            .await,
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        ));
        let live = super::load_rollout_assignment(
            &tx,
            rollout,
            "node-a",
            ModuleStaticDistributionRole::Api,
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            super::replayable_assignment_claim(&live, "agent-a", now),
            Some((fresh, preparation_expiry))
        );
        assert!(super::replayable_assignment_claim(&live, "agent-a", preparation_expiry).is_none());
        // A stale report cannot consume the replacement claim.
        let mut report = ModuleStaticDistributionAssignmentReport {
            claim_id: expired,
            rollout_id: rollout,
            node_id: "node-a".into(),
            role: ModuleStaticDistributionRole::Api,
            candidate_artifact_digest: digest('a'),
            expected_observation_revision: 0,
            phase: ModuleReconciliationPhase::Prepared,
            distribution_release_id: Uuid::new_v4(),
            distribution_release_revision: 1,
            composition_revision: 1,
            composition_digest: digest('b'),
            bundle_root_digest: digest('c'),
            role_set_digest: digest('d'),
            policy_revision: "policy-a".into(),
            executor_mode: ModuleStaticDistributionExecutorMode::StaticNative,
            health_evidence: None,
            failure: None,
            agent_id: "agent-a".into(),
            idempotency_key: Uuid::new_v4(),
        };
        assert!(matches!(
            super::update_rollout_assignment(&tx, &report, 1, &digest('e'), &now).await,
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        ));
        tx.execute_unprepared("UPDATE module_static_distribution_rollout_assignments SET claim_expires_at = '2000-01-01T00:00:00.000+00:00'").await.unwrap();
        report.claim_id = fresh;
        assert!(matches!(
            super::heartbeat_rollout_assignment(
                &tx,
                rollout,
                &ModuleStaticDistributionAssignmentHeartbeatCommand {
                    claim_id: fresh,
                    agent_id: "agent-a".into()
                }
            )
            .await,
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        ));
        assert!(matches!(
            super::update_rollout_assignment(&tx, &report, 1, &digest('e'), &now).await,
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        ));
        // Legacy sqlx timestamp forms must not be compared lexically with the
        // canonical clock, even if the same agent asks for a replay.
        for legacy in [
            "2000-01-01T00:00:00+00:00",
            "2999-01-01T00:00:00.123456+00:00",
            "2000-01-01 00:00:00",
        ] {
            tx.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_static_distribution_rollout_assignments SET claim_expires_at = ?1",
                vec![legacy.into()],
            ))
            .await
            .unwrap();
            let current = super::rollout_lease_database_now(&tx).await.unwrap();
            assert!(
                super::load_next_assignment_for_node(
                    &tx,
                    rollout,
                    super::claimable_phases(ModuleStaticDistributionRolloutStatus::Preparing),
                    "node-a",
                    "agent-a",
                    &current
                )
                .await
                .unwrap()
                .is_none()
            );
            assert!(matches!(
                super::heartbeat_rollout_assignment(
                    &tx,
                    rollout,
                    &ModuleStaticDistributionAssignmentHeartbeatCommand {
                        claim_id: fresh,
                        agent_id: "agent-a".into()
                    }
                )
                .await,
                Err(ModuleStaticDistributionRolloutError::ClaimConflict)
            ));
            assert!(matches!(
                super::update_rollout_assignment(&tx, &report, 1, &digest('e'), &current).await,
                Err(ModuleStaticDistributionRolloutError::ClaimConflict)
            ));
        }
        tx.rollback().await.unwrap();
    }

    // Exercises the real helper and PostgreSQL row lock; use a disposable DB.
    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_rollout_heartbeat_rechecks_expiry_after_row_lock_wait() {
        async fn connection(url: &str) -> sea_orm::DatabaseConnection {
            let mut options = sea_orm::ConnectOptions::new(url);
            options
                .max_connections(1)
                .min_connections(1)
                .sqlx_logging(false);
            Database::connect(options).await.unwrap()
        }
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").expect("test database URL");
        let locker = connection(&url).await;
        let worker = connection(&url).await;
        let monitor = connection(&url).await;
        let schema = format!("rollout_lease_test_{}", Uuid::new_v4().simple());
        locker.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET search_path TO {schema}; \
            CREATE TABLE module_static_distribution_rollout_assignments (rollout_id UUID NOT NULL, \
            active_claim_id UUID NOT NULL, claimed_by_agent TEXT NOT NULL, phase TEXT NOT NULL, claim_expires_at TIMESTAMPTZ NOT NULL, last_claimed_at TIMESTAMPTZ)")).await.unwrap();
        worker
            .execute_unprepared(&format!("SET search_path TO {schema}"))
            .await
            .unwrap();
        let pid: i32 = worker
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid".to_string(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "pid")
            .unwrap();
        let rollout = Uuid::new_v4();
        let claim = Uuid::new_v4();
        locker.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO module_static_distribution_rollout_assignments VALUES ($1,$2,'agent-a','active',clock_timestamp() + interval '2 seconds',NULL)",
            vec![rollout.into(), claim.into()])).await.unwrap();
        let tx = locker.begin().await.unwrap();
        tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT active_claim_id FROM module_static_distribution_rollout_assignments WHERE active_claim_id=$1 FOR UPDATE",
            vec![claim.into()])).await.unwrap();
        let task = tokio::spawn(async move {
            let worker_tx = worker.begin().await.unwrap();
            let result = super::heartbeat_rollout_assignment(
                &worker_tx,
                rollout,
                &ModuleStaticDistributionAssignmentHeartbeatCommand {
                    claim_id: claim,
                    agent_id: "agent-a".into(),
                },
            )
            .await;
            worker_tx.rollback().await.unwrap();
            result
        });
        let mut blocked = false;
        for _ in 0..100 {
            let row = monitor.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event_type='Lock') AS blocked",
                vec![pid.into()])).await.unwrap().unwrap();
            if row.try_get::<bool>("", "blocked").unwrap() {
                blocked = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(blocked, "heartbeat did not wait for the row lock");
        tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
        tx.commit().await.unwrap();
        assert!(matches!(
            task.await.unwrap(),
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        ));
        let row = locker.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT last_claimed_at FROM module_static_distribution_rollout_assignments WHERE active_claim_id=$1",
            vec![claim.into()])).await.unwrap().unwrap();
        assert!(
            row.try_get::<Option<chrono::DateTime<Utc>>>("", "last_claimed_at")
                .unwrap()
                .is_none()
        );
        locker
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    struct FixedStageTopology(super::ModuleStaticDistributionTopologySnapshot);

    #[async_trait::async_trait]
    impl super::ModuleStaticDistributionTopologyResolver for FixedStageTopology {
        async fn resolve(
            &self,
            _: &super::ModuleStaticDistributionRelease,
            _: &str,
        ) -> Result<
            super::ModuleStaticDistributionTopologySnapshot,
            super::ModuleStaticDistributionTopologyResolveError,
        > {
            Ok(self.0.clone())
        }
    }

    struct TestNativeMaintenanceGate;

    #[async_trait::async_trait]
    impl super::ModuleStaticDistributionRolloutAuthorizer for TestNativeMaintenanceGate {
        async fn authorize_native_update_stage(
            &self,
            _transaction: &sea_orm::DatabaseTransaction,
            command: &ModuleStaticDistributionRolloutRequest,
            _: &super::ModuleStaticNativeUpdateStage,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            if command.installer_preparation_digest.as_deref() == Some(digest('c').as_str()) {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "fixture update approval missing".into(),
                ))
            }
        }

        async fn authorize_native_activation_intent(
            &self,
            tx: &sea_orm::DatabaseTransaction,
            command: &super::ModuleStaticNativeActivationCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            use super::*;
            let backend = SupportedBackend::new(tx.get_database_backend()).unwrap();
            let approved = tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM fixture_activation_approvals WHERE proof = {} AND actor = {}",
                    backend.placeholder(1), backend.placeholder(2)),
                vec![command.expected_observation_digest.clone().into(), command.context.actor_id.to_string().into()],
            )).await.unwrap().is_some();
            if approved {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "fixture activation approval absent".into(),
                ))
            }
        }

        async fn authorize_native_serving_intent(
            &self,
            tx: &sea_orm::DatabaseTransaction,
            command: &super::ModuleStaticNativeServingAuthorizationCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            use super::*;
            let backend = SupportedBackend::new(tx.get_database_backend()).unwrap();
            let approved = tx
                .query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "SELECT 1 FROM fixture_serving_approvals WHERE proof = {} AND actor = {}",
                        backend.placeholder(1),
                        backend.placeholder(2)
                    ),
                    vec![
                        command.evidence_digest.clone().into(),
                        command.context.actor_id.to_string().into(),
                    ],
                ))
                .await
                .unwrap()
                .is_some();
            if approved {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "fixture serving approval absent".into(),
                ))
            }
        }

        async fn authorize_native_ingress_intent(
            &self,
            tx: &sea_orm::DatabaseTransaction,
            command: &super::ModuleStaticNativeIngressAuthorizationCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            use super::*;
            let backend = SupportedBackend::new(tx.get_database_backend()).unwrap();
            let approved = tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM fixture_ingress_approvals WHERE plan = {} AND proof = {} AND actor = {}",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)),
                vec![command.expected_plan_digest.clone().into(), command.evidence_digest.clone().into(),
                    command.context.actor_id.to_string().into()],
            )).await.unwrap().is_some();
            if approved {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "fixture ingress approval absent".into(),
                ))
            }
        }

        async fn authorize_native_traffic_intent(
            &self,
            tx: &sea_orm::DatabaseTransaction,
            command: &super::ModuleStaticNativeTrafficAuthorizationCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            use super::*;
            let backend = SupportedBackend::new(tx.get_database_backend()).unwrap();
            let accepted = tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM fixture_traffic_approvals WHERE plan = {} AND attestation = {} AND operator = {}",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)),
                vec![
                    command.expected_plan_digest.clone().into(),
                    command.attestation_digest.clone().into(),
                    command.context.actor_id.to_string().into(),
                ],
            )).await.unwrap().is_some();
            if accepted {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "fixture has no independent traffic approval".into(),
                ))
            }
        }

        async fn authorize_native_worker_intent(
            &self,
            transaction: &sea_orm::DatabaseTransaction,
            command: &super::ModuleStaticNativeWorkerAuthorizationCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            use super::*;
            let backend = SupportedBackend::new(transaction.get_database_backend()).unwrap();
            let found = transaction.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM fixture_worker_approvals WHERE plan = {} AND evidence = {} AND actor = {}",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)),
                vec![
                    command.expected_plan_digest.clone().into(),
                    command.worker_evidence_digest.clone().into(),
                    command.context.actor_id.to_string().into(),
                ],
            )).await.unwrap().is_some();
            if found {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "fixture has no worker approval".into(),
                ))
            }
        }

        async fn authorize_native_launch_intent(
            &self,
            transaction: &sea_orm::DatabaseTransaction,
            command: &super::ModuleStaticNativeLaunchAuthorizationCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            let backend = super::SupportedBackend::new(transaction.get_database_backend()).unwrap();
            let found = transaction.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM fixture_launch_approvals WHERE plan = {} AND evidence = {} AND actor = {}",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)),
                vec![
                    command.expected_launch_plan_digest.clone().into(),
                    command.signed_evidence_digest.clone().into(),
                    command.context.actor_id.to_string().into(),
                ],
            )).await.unwrap().is_some();
            if found {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "no launch approval".into(),
                ))
            }
        }

        async fn authorize_native_drain_intent(
            &self,
            transaction: &sea_orm::DatabaseTransaction,
            command: &super::ModuleStaticNativeDrainAuthorizationCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            let backend = super::SupportedBackend::new(transaction.get_database_backend()).unwrap();
            let approved = transaction.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM fixture_maintenance_approvals WHERE plan = {} AND evidence = {} AND actor = {}",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)),
                vec![
                    command.expected_plan_digest.clone().into(),
                    command.maintenance_evidence_digest.clone().into(),
                    command.context.actor_id.to_string().into(),
                ],
            )).await.unwrap().is_some();
            if approved {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "missing fixture approval".into(),
                ))
            }
        }

        async fn authorize_native_recovery_drain_intent(
            &self,
            tx: &sea_orm::DatabaseTransaction,
            command: &super::ModuleStaticNativeDrainAuthorizationCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            let backend = super::SupportedBackend::new(tx.get_database_backend()).unwrap();
            let approved = tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT 1 FROM fixture_recovery_stop_approvals WHERE plan = {} AND evidence = {} AND actor = {}",
                    backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)),
                vec![
                    command.expected_plan_digest.clone().into(),
                    command.maintenance_evidence_digest.clone().into(),
                    command.context.actor_id.to_string().into(),
                ],
            )).await.unwrap().is_some();
            if approved {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "missing independent recovery fixture approval".into(),
                ))
            }
        }

        async fn authorize_request(
            &self,
            _transaction: &sea_orm::DatabaseTransaction,
            _: &ModuleStaticDistributionRolloutRequest,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            panic!("maintenance fixture must not choose a rollout")
        }
        async fn authorize_report(
            &self,
            _transaction: &sea_orm::DatabaseTransaction,
            _: &ModuleStaticDistributionAssignmentReport,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            panic!("maintenance fixture must not report agent observations")
        }
        async fn authorize_assignment_claim(
            &self,
            _transaction: &sea_orm::DatabaseTransaction,
            _: &ModuleStaticDistributionAssignmentClaimCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            panic!("maintenance fixture must not operate assignment leases")
        }
        async fn authorize_assignment_heartbeat(
            &self,
            _transaction: &sea_orm::DatabaseTransaction,
            _: &ModuleStaticDistributionAssignmentHeartbeatCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            panic!("maintenance fixture must not operate assignment leases")
        }
        async fn authorize_recovery(
            &self,
            _transaction: &sea_orm::DatabaseTransaction,
            request: &super::ModuleStaticDistributionRecoveryRequest,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            if request.reason == "native serving continuity fixture" {
                Ok(())
            } else {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "unexpected recovery fixture".into(),
                ))
            }
        }
    }

    // The unoptimized native drain state machine includes the launch, serving
    // and Recovery branches even in database-only cases. Give only these
    // tests a bounded stack budget; do not change production thread defaults
    // or depend on RUST_MIN_STACK being set by a particular CI runner.
    fn run_native_drain_fixture<F, Fut>(run: F)
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()>,
    {
        let result = std::thread::Builder::new()
            .name("native-drain-fixture".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("native drain fixture runtime")
                    .block_on(run());
            })
            .expect("native drain fixture thread")
            .join();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    #[test]
    fn sqlite_native_staging_keeps_old_lease_until_drain_or_loss_of_health() {
        run_native_drain_fixture(verify_sqlite_native_staging);
    }

    async fn verify_sqlite_native_staging() {
        for scenario in [
            "update-stage",
            "maintenance-window",
            "approved",
            "epoch-changed",
            "unhealthy",
            "workers",
            "workers-stale",
            "workers-expired",
            "workers-serving-expired",
            "workers-active",
            "workers-active-recovery",
            "workers-active-expired",
        ] {
            let db = Database::connect("sqlite::memory:").await.unwrap();
            Box::pin(verify_native_drain_gate(&db, scenario, None)).await;
        }
    }

    #[test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL with CREATE DATABASE and schema privileges"]
    fn postgres_native_drain_requires_an_exact_maintenance_decision() {
        run_native_drain_fixture(verify_postgres_native_drain_with_stock);
    }

    async fn verify_postgres_native_drain_with_stock() {
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").expect("test database URL");
        let scenarios = [
            "update-stage",
            "maintenance-window",
            "approved",
            "revoked-pipe",
            "serving-revoked-pipe",
            "serving-expiry-pipe",
            "serving-active-pipe",
            "unapproved-pipe",
            "epoch-changed",
            "unhealthy",
            "workers",
            "workers-stale",
            "workers-expired",
            "workers-serving-expired",
            "workers-active",
            "workers-active-recovery",
            "workers-active-expired",
        ];
        let stock = std::env::var_os("RUSTOK_NATIVE_STOCK_ACTIVATION_FIXTURE").is_some();
        let agent = std::env::var_os("RUSTOK_NATIVE_STOCK_PAUSED_AGENT_TEST").is_some();
        assert!(
            !agent || stock,
            "stock agent needs the CLI/controller TLS fixture"
        );
        assert!(
            !stock_activation::with_version_migration()
                || (stock
                    && agent
                    && stock_activation::with_agent_cutover()
                    && stock_activation::predecessor_binary().is_some()),
            "version migration needs both Digital Case binaries and the complete stock fixture",
        );
        assert!(
            !stock_activation::with_recovery_cli()
                || (stock
                    && agent
                    && stock_activation::with_agent_cutover()
                    && stock_activation::predecessor_binary().is_some()
                    && !stock_activation::with_version_migration()),
            "Recovery CLI fixture requires the compatible two-artifact managed cutover",
        );
        assert!(
            !stock_activation::with_recovery_serving_cutover()
                || (stock
                    && agent
                    && stock_activation::with_agent_cutover()
                    && stock_activation::with_recovery_cli()
                    && stock_activation::with_recovery_execution()
                    && std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_LAUNCH_CLI").is_some()
                    && std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_BOOT_AGENT").is_some()
                    && std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_BRIDGE").is_some()),
            "permanent Recovery requires the actual compatible two-artifact execution and boot bridge"
        );
        let scenarios: &[&str] = if agent {
            &["stock-agent-paused"]
        } else if stock {
            &["serving-active-pipe"]
        } else {
            &scenarios
        };
        if stock {
            assert!(std::env::var_os("RUSTOK_NATIVE_SUCCESSOR_BOOT_TEST_BINARY").is_some());
        }
        for &scenario in scenarios {
            if matches!(
                scenario,
                "approved"
                    | "revoked-pipe"
                    | "serving-revoked-pipe"
                    | "serving-expiry-pipe"
                    | "serving-active-pipe"
                    | "unapproved-pipe"
                    | "stock-agent-paused"
            ) && let Some(binary) = std::env::var_os("RUSTOK_NATIVE_SUCCESSOR_BOOT_TEST_BINARY")
            {
                let update_rehearsal = scenario == "stock-agent-paused"
                    && stock_activation::predecessor_binary().is_some();
                let recovery_rehearsal = update_rehearsal && stock_activation::with_recovery_cli();
                with_owned_native_boot_databases(
                    &url,
                    update_rehearsal,
                    recovery_rehearsal,
                    move |database, update, recovery| async move {
                        let child_db = database.connection();
                        let boot = SuccessorBootFixture::new(
                            std::path::PathBuf::from(binary),
                            database,
                            update,
                            recovery,
                        );
                        // The native owner internally owns processes and tasks
                        // that are not direct children of this test. Retain
                        // the entire group if their existing drain protocol
                        // does not reach its successful terminal assertions.
                        let completion = boot.database.require_external_completion();
                        if scenario != "unapproved-pipe" {
                            boot.prepare_existing_runtime().await;
                        } else {
                            child_db
                                .execute_unprepared(
                                    "CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY);
                                 CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY);",
                                )
                                .await?;
                        }
                        Box::pin(verify_native_drain_gate(&child_db, scenario, Some(&boot))).await;
                        assert!(
                            tokio::net::TcpStream::connect(("127.0.0.1", boot.port))
                                .await
                                .is_err(),
                            "native successor listener remained after owner completion"
                        );
                        completion.confirm();
                        Ok(())
                    },
                )
                .await;
                continue;
            }
            verify_owned_native_drain_database_only(&url, scenario).await;
        }
    }

    // The update and recovery rehearsal each restore a distinct fresh
    // database. Acquire the exact complete group before launching any native
    // process; never allow one cleanup to race another store's owner.
    async fn with_owned_native_boot_databases<F, Fut, R>(
        admin_url: &str,
        update_rehearsal: bool,
        recovery_rehearsal: bool,
        run: F,
    ) -> R
    where
        F: FnOnce(
                rustok_test_utils::postgres_fixture::PostgresDatabase,
                Option<rustok_test_utils::postgres_fixture::PostgresDatabase>,
                Option<rustok_test_utils::postgres_fixture::PostgresDatabase>,
            ) -> Fut
            + Send
            + 'static,
        Fut: std::future::Future<Output = Result<R, sea_orm::DbErr>> + Send + 'static,
        R: Send + 'static,
    {
        use rustok_test_utils::{
            postgres_fixture::{with_postgres_database, with_postgres_databases},
            unique_postgres_database_name,
        };
        assert!(!recovery_rehearsal || update_rehearsal);
        let primary = unique_postgres_database_name("native_boot_test");
        match (update_rehearsal, recovery_rehearsal) {
            (false, false) => {
                with_postgres_database(admin_url, &primary, move |db| run(db, None, None))
                    .await
                    .unwrap()
            }
            (true, false) => {
                let update = unique_postgres_database_name("native_boot_test_rehearsal");
                with_postgres_databases(admin_url, [&primary, &update], move |[db, update]| {
                    run(db, Some(update), None)
                })
                .await
                .unwrap()
            }
            (true, true) => {
                let update = unique_postgres_database_name("native_boot_test_rehearsal");
                let recovery = unique_postgres_database_name("native_boot_test_rehearsal");
                with_postgres_databases(
                    admin_url,
                    [&primary, &update, &recovery],
                    move |[db, update, recovery]| run(db, Some(update), Some(recovery)),
                )
                .await
                .unwrap()
            }
            (false, true) => unreachable!("recovery requires an update rehearsal"),
        }
    }

    #[tokio::test]
    #[ignore = "requires explicit disposable RUSTOK_MODULES_TEST_DATABASE_URL with CREATE DATABASE"]
    async fn postgres_native_boot_database_group_ownership() {
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").expect("disposable URL");
        let admin = Database::connect(url.as_str()).await.unwrap();
        for (update, recovery, count) in [(false, false, 1), (true, false, 2), (true, true, 3)] {
            let names = with_owned_native_boot_databases(
                &url,
                update,
                recovery,
                move |primary, update, recovery| async move {
                    #[cfg(unix)]
                    if count == 1 {
                        stock_activation::assert_registered_stock_cli_contract(&primary).await;
                    }
                    let mut names = Vec::new();
                    for store in std::iter::once(primary).chain(update).chain(recovery) {
                        let db = store.connection();
                        let row = db
                            .query_one_raw(Statement::from_string(
                                DbBackend::Postgres,
                                "SELECT current_database() AS name",
                            ))
                            .await?
                            .unwrap();
                        let name: String = row.try_get("", "name")?;
                        assert!(!names.contains(&name));
                        names.push(name);
                        // Creating the same table in each store proves isolation.
                        db.execute_unprepared(
                            "CREATE TABLE fixture_native_group (id INT PRIMARY KEY)",
                        )
                        .await?;
                    }
                    assert_eq!(names.len(), count);
                    Ok(names)
                },
            )
            .await;
            for name in names {
                let row = admin
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1) AS present",
                        [name.into()],
                    ))
                    .await
                    .unwrap()
                    .unwrap();
                assert!(!row.try_get::<bool>("", "present").unwrap());
            }
        }
        admin.close().await.unwrap();
    }

    // All database-only scenarios use an exclusively acquired physical database.
    // Retain the schema-scoped witness for cases that explicitly need it; the
    // single-session pool keeps its search_path local to that scenario.
    async fn verify_owned_native_drain_database_only(admin_url: &str, scenario: &'static str) {
        use rustok_test_utils::{
            postgres_fixture::with_postgres_database, unique_postgres_database_name,
        };

        let database_name = unique_postgres_database_name("native_drain_test");
        with_postgres_database(admin_url, &database_name, move |fixture| async move {
            if matches!(scenario, "workers-active" | "workers-active-recovery") {
                // The journal is deliberately read in public, never from a
                // spoofable search_path. Give this owner-only fixture its own
                // database rather than adding a journal to the admin target.
                let db = fixture.connection();
                db.execute_unprepared(
                    "CREATE TABLE public.seaql_migrations (version TEXT PRIMARY KEY, applied_at BIGINT NOT NULL);
                     INSERT INTO public.seaql_migrations VALUES ('fixture_version', 1);
                     CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY);
                     CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY);",
                ).await?;
                Box::pin(verify_native_drain_gate(&db, scenario, None)).await;
            } else {
                let db = fixture.connect_single_session().await?;
                let schema = format!("native_drain_test_{}", Uuid::new_v4().simple());
                db.execute_unprepared(&format!(
                    "CREATE SCHEMA {schema}; SET search_path TO {schema}"
                )).await?;
                // These selected owner migrations reference registry tables, but
                // never read or mutate live registry records.
                db.execute_unprepared(
                    "CREATE TABLE registry_module_releases (id TEXT PRIMARY KEY);
                     CREATE TABLE registry_publish_requests (id TEXT PRIMARY KEY);",
                ).await?;
                Box::pin(verify_native_drain_gate(&db, scenario, None)).await;
                db.execute_unprepared("RESET search_path").await?;
            }
            Ok::<_, sea_orm::DbErr>(())
        }).await.unwrap();
    }

    #[test]
    #[ignore = "requires explicit disposable RUSTOK_MODULES_TEST_DATABASE_URL with CREATE DATABASE"]
    fn postgres_native_drain_database_only_ownership() {
        run_native_drain_fixture(verify_postgres_native_drain_database_only);
    }

    async fn verify_postgres_native_drain_database_only() {
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL")
            .expect("disposable test database URL");
        // Exercise the one-session schema path, public journal path and
        // distinct permanent Recovery owner transition without native hosts.
        for scenario in [
            "maintenance-window",
            "workers-active",
            "workers-active-recovery",
        ] {
            verify_owned_native_drain_database_only(&url, scenario).await;
        }
    }

    async fn verify_native_drain_gate(
        db: &sea_orm::DatabaseConnection,
        scenario: &str,
        boot: Option<&SuccessorBootFixture>,
    ) {
        use super::*;
        use crate::distribution_release::{
            ModuleStaticDistributionReleaseInsert, advance_release_state_optional,
            insert_admission, insert_release,
        };

        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        if boot.is_none() || scenario == "unapproved-pipe" {
            let schema = SchemaManager::new(db);
            let mut migrations = crate::migrations::migrations();
            for name in [
                "m20260722_000034_static_promotions",
                "m20260722_000035_static_distribution_rollouts",
                "m20261021_000055_module_security_epoch",
                "m20261213_000324_native_predecessor_drains",
                "m20261214_000325_native_drain_authorizations",
                "m20261214_000326_native_launch_authorizations",
                "m20261214_000327_native_launch_boot",
                "m20261214_000328_native_worker_admissions",
                "m20261214_000329_native_traffic_authorizations",
                "m20261214_000330_native_ingress_authorizations",
                "m20261214_000331_native_ingress_observations",
                "m20261214_000332_native_serving_leases",
                "m20261214_000333_native_drain_decision_expiry",
                "m20261214_000334_native_serving_activations",
                "m20261214_000335_native_activation_continuity",
            ] {
                let index = migrations.iter().position(|m| m.name() == name).unwrap();
                migrations.swap_remove(index).up(&schema).await.unwrap();
            }
        }
        db.execute_unprepared("CREATE TABLE IF NOT EXISTS module_static_tenant_lifecycle (active_idempotency_key TEXT, claim_owner TEXT NOT NULL)")
            .await.unwrap();

        let service = SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
            db.clone(),
            ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(CapturingEventWriter::default())),
        );
        db.execute_unprepared(
            "CREATE TABLE fixture_maintenance_approvals (plan TEXT NOT NULL, evidence TEXT NOT NULL, actor TEXT NOT NULL)"
        ).await.unwrap();
        let gate = SeaOrmModuleStaticDistributionRolloutService {
            db: db.clone(),
            authorizer: TestNativeMaintenanceGate,
            topology: (),
            infrastructure: ControlPlaneInfrastructure::default(),
        };
        let claim_command = ModuleStaticDistributionAssignmentClaimCommand {
            node_id: Uuid::new_v4().to_string(),
            agent_id: "agent-a".into(),
        };
        let report_from = |work: &ModuleStaticDistributionAssignmentWorkItem, phase| {
            ModuleStaticDistributionAssignmentReport {
                claim_id: work.claim_id,
                rollout_id: work.rollout.rollout_id,
                node_id: work.assignment.node_id.clone(),
                role: work.assignment.role,
                candidate_artifact_digest: work.assignment.candidate_artifact_digest.clone(),
                expected_observation_revision: work.expected_observation_revision,
                phase,
                distribution_release_id: work.rollout.distribution_release_id,
                distribution_release_revision: work.rollout.distribution_release_revision,
                composition_revision: work.rollout.composition_revision,
                composition_digest: work.rollout.composition_digest.clone(),
                bundle_root_digest: work.rollout.bundle_root_digest.clone(),
                role_set_digest: work.rollout.role_set_digest.clone(),
                policy_revision: work.rollout.policy_revision.clone(),
                executor_mode: work.rollout.executor_mode,
                health_evidence: matches!(
                    phase,
                    ModuleReconciliationPhase::Healthy | ModuleReconciliationPhase::Active
                )
                .then(|| ModuleReconciliationEvidence {
                    reference: "health:test".into(),
                    digest: digest('f'),
                }),
                failure: (phase == ModuleReconciliationPhase::Failed).then(|| {
                    ModuleReconciliationFailure {
                        code: "not-ready".into(),
                        detail: "fixture stopped".into(),
                    }
                }),
                agent_id: claim_command.agent_id.clone(),
                idempotency_key: Uuid::new_v4(),
            }
        };
        let mut old: Option<ModuleStaticDistributionRollout> = None;
        let mut old_lease: Option<ModuleStaticDistributionAssignmentWorkItem> = None;
        for (revision, hash) in [(1, 'a'), (2, 'b')] {
            let tx = db.begin().await.unwrap();
            let release_state = load_release_state(&tx, true).await.unwrap();
            // Seed build/admission evidence in the owner-local DB; drive
            // observations and convergence through the actual native port.
            let mut release = release_record_fixture(
                Uuid::new_v4(),
                ModuleStaticDistributionReleaseStatus::Admitted,
            );
            release.release_revision = release_state.revision + 1;
            release.composition_revision = revision;
            // Admission-time lineage is deliberately absent even for the
            // replacement. Request, activation and Recovery must derive
            // the predecessor from the actual observed rollout, not this
            // historical admission field.
            release.predecessor_release_id = None;
            let artifact_digest = if revision == 2 {
                boot.map(|boot| boot.artifact_digest.clone())
                    .unwrap_or_else(|| digest(hash))
            } else if scenario == "stock-agent-paused"
                && let Some(path) = stock_activation::predecessor_binary()
            {
                stock_activation::file_digest(&path)
            } else {
                digest(hash)
            };
            // Test bundles must be distinct when their role bytes differ.
            // Materialization correctly refuses two images in the same bundle slot.
            release.evidence.bundle_root_digest =
                digest_json(&("fixture.native.monolith.bundle", &artifact_digest)).unwrap();
            insert_staging_test_build(&tx, &mut release, artifact_digest.clone()).await;
            insert_release(
                &tx,
                ModuleStaticDistributionReleaseInsert {
                    distribution_release_id: release.distribution_release_id,
                    predecessor_release_id: release.predecessor_release_id,
                    release_revision: release.release_revision,
                    actor_id: release.admitted_by,
                    admitted_at: release.admitted_at,
                    distribution_build_id: release.distribution_build_id,
                    composition_revision: release.composition_revision,
                    composition_digest: &release.composition_digest,
                    evidence: &release.evidence,
                },
            )
            .await
            .unwrap();
            insert_admission(
                &tx,
                Uuid::new_v4(),
                release.distribution_release_id,
                &release.admission,
                release.verified_at,
            )
            .await
            .unwrap();
            advance_release_state_optional(
                &tx,
                release_state.revision,
                release.release_revision,
                release_state.active_release_id,
            )
            .await
            .unwrap();
            let state = load_rollout_state(&tx, true).await.unwrap();
            let rollout_id = Uuid::new_v4();
            let command = ModuleStaticDistributionRolloutRequest {
                distribution_release_id: release.distribution_release_id,
                expected_release_state_revision: release.release_revision,
                expected_distribution_release_revision: release.release_revision,
                expected_rollout_state_revision: state.revision,
                policy_revision: "policy-1".into(),
                installer_preparation_digest: None,
                context: ModuleCommandContext {
                    actor_id: release.admitted_by,
                    tenant_id: None,
                    trace_id: "native-staging-test".into(),
                    correlation_id: Uuid::new_v4(),
                    idempotency_key: Uuid::new_v4(),
                },
            };
            let assignments = vec![ModuleStaticDistributionAssignment {
                node_id: claim_command.node_id.clone(),
                role: ModuleStaticDistributionRole::Monolith,
                candidate_artifact_digest: artifact_digest,
            }];
            let topology = ModuleStaticDistributionTopologySnapshot {
                topology_reference: "topology:portable-a".into(),
                topology_digest: module_static_distribution_topology_digest(
                    "topology:portable-a",
                    &assignments,
                )
                .unwrap(),
                assignments,
            };
            if scenario == "update-stage" && revision == 2 {
                tx.commit().await.unwrap();
                let mut command = command;
                command.installer_preparation_digest = Some(digest('c'));
                let incumbent = old.as_ref().unwrap();
                let owner = SeaOrmModuleStaticDistributionRolloutService {
                    db: db.clone(),
                    authorizer: TestNativeMaintenanceGate,
                    topology: FixedStageTopology(topology),
                    infrastructure: ControlPlaneInfrastructure::default()
                        .with_transactional_event_writer(Arc::new(CapturingEventWriter::default())),
                };
                let binding = crate::resolve_static_distribution_install_binding(
                    db,
                    release.distribution_release_id,
                )
                .await
                .unwrap();
                let stage = ModuleStaticNativeUpdateStage {
                    predecessor_rollout_id: incumbent.rollout_id,
                    node_id: claim_command.node_id.clone(),
                    expires_at: Utc::now() + chrono::Duration::seconds(30),
                };
                let mut without_approval = command.clone();
                without_approval.installer_preparation_digest = Some(digest('d'));
                assert!(matches!(
                    owner
                        .request_native_update_stage(without_approval, &binding, &stage)
                        .await,
                    Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_)),
                ));
                let mut wrong_predecessor = stage.clone();
                wrong_predecessor.predecessor_rollout_id = Uuid::new_v4();
                assert!(matches!(
                    owner
                        .request_native_update_stage(command.clone(), &binding, &wrong_predecessor)
                        .await,
                    Err(ModuleStaticDistributionRolloutError::StaleRollout),
                ));
                let mut expired = stage.clone();
                expired.expires_at = Utc::now() - chrono::Duration::seconds(1);
                assert!(matches!(
                    owner
                        .request_native_update_stage(command.clone(), &binding, &expired)
                        .await,
                    Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_)),
                ));
                assert_eq!(owner.state().await.unwrap(), state);
                let submitted = owner
                    .request_native_update_stage(command.clone(), &binding, &stage)
                    .await
                    .unwrap();
                let replay = owner
                    .request_native_update_stage(command, &binding, &stage)
                    .await
                    .unwrap();
                assert!(!replay.created);
                assert_eq!(submitted.rollout_id, replay.rollout_id);
                assert_eq!(
                    submitted.status,
                    ModuleStaticDistributionRolloutStatus::Preparing
                );
                let after = owner.state().await.unwrap();
                assert_eq!(after.observed_id, Some(incumbent.rollout_id));
                assert_eq!(after.desired_id, Some(submitted.rollout_id));
                let candidate = owner.get(submitted.rollout_id).await.unwrap();
                assert_eq!(candidate.predecessor_rollout_id, Some(incumbent.rollout_id));
                let claim = old_lease.as_ref().unwrap();
                assert!(
                    service
                        .heartbeat_assignment(ModuleStaticDistributionAssignmentHeartbeatCommand {
                            claim_id: claim.claim_id,
                            agent_id: claim_command.agent_id.clone(),
                        })
                        .await
                        .unwrap()
                        .remaining_window()
                        .is_some()
                );
                assert!(
                    service
                        .claim_native_drain(ModuleStaticNativeDrainClaimCommand {
                            predecessor_rollout_id: incumbent.rollout_id,
                            dispatch_key: Uuid::new_v4(),
                            node_id: stage.node_id,
                            actor_id: Uuid::new_v4(),
                        })
                        .await
                        .unwrap()
                        .is_none()
                );
                return;
            }

            insert_rollout(
                &tx,
                RolloutInsert {
                    rollout_id,
                    predecessor_rollout_id: old.as_ref().map(|r| r.rollout_id),
                    rollout_revision: revision,
                    release: &release,
                    topology: &topology,
                    command: &command,
                    transition_kind: ModuleStaticDistributionTransitionKind::Update,
                },
            )
            .await
            .unwrap();
            insert_rollout_assignments(&tx, rollout_id, &topology.assignments, old.as_ref())
                .await
                .unwrap();
            advance_rollout_state(
                &tx,
                state.revision,
                state.revision + 1,
                Some(rollout_id),
                state.observed_id,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();

            if revision == 1 {
                for phase in [
                    ModuleReconciliationPhase::Prepared,
                    ModuleReconciliationPhase::Healthy,
                    ModuleReconciliationPhase::Active,
                ] {
                    let work = service
                        .claim_assignment(claim_command.clone())
                        .await
                        .unwrap()
                        .unwrap();
                    service
                        .report_assignment(report_from(&work, phase))
                        .await
                        .unwrap();
                }
                old_lease = service
                    .claim_assignment(claim_command.clone())
                    .await
                    .unwrap();
                old = Some(load_rollout(db, rollout_id, false).await.unwrap());
                continue;
            }

            let lease = old_lease.as_ref().unwrap();
            let heartbeat = ModuleStaticDistributionAssignmentHeartbeatCommand {
                claim_id: lease.claim_id,
                agent_id: claim_command.agent_id.clone(),
            };
            assert!(
                service
                    .heartbeat_assignment(heartbeat.clone())
                    .await
                    .unwrap()
                    .remaining_window()
                    .is_some()
            );
            assert!(matches!(
                service
                    .heartbeat_assignment(ModuleStaticDistributionAssignmentHeartbeatCommand {
                        agent_id: "unrelated-agent".into(),
                        ..heartbeat.clone()
                    })
                    .await,
                Err(ModuleStaticDistributionRolloutError::ClaimConflict)
            ));
            assert!(
                gate.inspect_native_drain_plan(rollout_id, &claim_command.node_id)
                    .await
                    .is_err()
            );
            let preparing = service
                .claim_preparation(claim_command.clone())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(preparing.rollout.rollout_id, rollout_id);
            let prepared = service
                .report_assignment(report_from(&preparing, ModuleReconciliationPhase::Prepared))
                .await
                .unwrap();
            assert!(
                service
                    .claim_assignment(claim_command.clone())
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(
                service
                    .heartbeat_assignment(heartbeat.clone())
                    .await
                    .unwrap()
                    .remaining_window()
                    .is_some()
            );

            if scenario != "unhealthy" {
                let state = load_rollout_state(db, false).await.unwrap();
                let plan = gate
                    .inspect_native_drain_plan(rollout_id, &claim_command.node_id)
                    .await
                    .unwrap();
                if scenario == "stock-agent-paused"
                    && let Some(predecessor) = stock_activation::predecessor_binary()
                {
                    let boot = boot.unwrap();
                    let Some(receipt) = stock_activation::run_real_predecessor_drain(
                        db,
                        boot,
                        &predecessor,
                        &plan,
                        &command.context,
                    )
                    .await
                    else {
                        assert_eq!(load_rollout_state(db, false).await.unwrap(), state);
                        return;
                    };
                    stock_activation::record_compatible_release_evidence(db, boot).await;
                    verify_launch_gate(
                        db,
                        &gate,
                        &command.context,
                        rollout_id,
                        &claim_command.node_id,
                        &receipt,
                        Some(boot),
                        scenario,
                    )
                    .await;
                    let next = load_rollout_state(db, false).await.unwrap();
                    if stock_activation::with_recovery_cli() {
                        let recovery = load_rollout(db, next.desired_id.unwrap(), false)
                            .await
                            .unwrap();
                        assert_eq!(
                            recovery.transition_kind,
                            ModuleStaticDistributionTransitionKind::Recovery
                        );
                        assert_eq!(recovery.predecessor_rollout_id, Some(rollout_id));
                        if stock_activation::with_recovery_serving_cutover() {
                            assert_eq!(
                                recovery.status,
                                ModuleStaticDistributionRolloutStatus::Converged
                            );
                        }
                    } else {
                        assert_eq!(next.desired_id, Some(rollout_id));
                    }
                    assert_eq!(
                        next.observed_id,
                        if stock_activation::with_recovery_serving_cutover() {
                            next.desired_id
                        } else if stock_activation::with_agent_cutover() {
                            Some(rollout_id)
                        } else {
                            state.observed_id
                        }
                    );
                    return;
                }
                let mut drain = ModuleStaticNativePredecessorDrainCommand {
                    rollout_id,
                    predecessor_rollout_id: lease.rollout.rollout_id,
                    node_id: claim_command.node_id.clone(),
                    expected_rollout_state_revision: state.revision,
                    candidate_observation_revision: prepared.observation_revision,
                    predecessor_observation_revision: lease.expected_observation_revision,
                    candidate_artifact_digest: preparing.assignment.candidate_artifact_digest,
                    predecessor_artifact_digest: lease.assignment.candidate_artifact_digest.clone(),
                    predecessor_pid: 42,
                    context: command.context.clone(),
                };
                assert!(matches!(
                    service
                        .record_attested_native_predecessor_drain(drain.clone())
                        .await,
                    Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
                ));
                let mut intent = ModuleStaticNativeDrainAuthorizationCommand {
                    rollout_id,
                    node_id: claim_command.node_id.clone(),
                    expected_plan_digest: plan.plan_digest,
                    maintenance_evidence_digest: digest('6'),
                    expires_at: Utc::now() + chrono::Duration::seconds(120),
                    context: command.context,
                };
                intent.context.idempotency_key = Uuid::new_v4();
                assert!(matches!(
                    gate.authorize_native_drain(intent.clone()).await,
                    Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
                ));
                db.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "INSERT INTO fixture_maintenance_approvals VALUES ({}, {}, {})",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3)
                    ),
                    vec![
                        intent.expected_plan_digest.clone().into(),
                        intent.maintenance_evidence_digest.clone().into(),
                        intent.context.actor_id.to_string().into(),
                    ],
                ))
                .await
                .unwrap();
                let dispatch = ModuleStaticNativeDrainClaimCommand {
                    predecessor_rollout_id: drain.predecessor_rollout_id,
                    dispatch_key: Uuid::new_v4(),
                    node_id: drain.node_id.clone(),
                    actor_id: Uuid::new_v4(),
                };
                assert!(
                    service
                        .claim_native_drain(dispatch.clone())
                        .await
                        .unwrap()
                        .is_none()
                );
                if scenario == "maintenance-window" {
                    let mut expired = intent.clone();
                    expired.expires_at = Utc::now() - chrono::Duration::seconds(1);
                    assert!(matches!(
                        gate.authorize_native_drain(expired).await,
                        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
                    ));
                    intent.expires_at = Utc::now() + chrono::Duration::seconds(3);
                }
                if backend == super::SupportedBackend::Sqlite && scenario == "approved" {
                    db.execute_unprepared("CREATE TRIGGER fixture_revoke_drain_authority AFTER INSERT ON module_static_native_drain_authorizations BEGIN DELETE FROM fixture_maintenance_approvals WHERE plan = NEW.plan_digest; END").await.unwrap();
                    assert!(matches!(
                        gate.authorize_native_drain(intent.clone()).await,
                        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
                    ));
                    assert!(
                        service
                            .claim_native_drain(dispatch.clone())
                            .await
                            .unwrap()
                            .is_none()
                    );
                    db.execute_unprepared("DROP TRIGGER fixture_revoke_drain_authority")
                        .await
                        .unwrap();
                }
                gate.authorize_native_drain(intent.clone()).await.unwrap();
                gate.authorize_native_drain(intent.clone()).await.unwrap();
                assert!(
                    service
                        .claim_native_recovery_drain(dispatch.clone())
                        .await
                        .unwrap()
                        .is_none(),
                    "Recovery must not dispatch Update maintenance"
                );
                if scenario == "maintenance-window" {
                    // Simulate a still-undispatched authorization from the
                    // published pre-deadline schema. It cannot issue a stop.
                    db.execute_unprepared("UPDATE module_static_native_drain_authorizations SET decision_expires_at = NULL")
                        .await.unwrap();
                    assert!(
                        service
                            .claim_native_drain(dispatch.clone())
                            .await
                            .unwrap()
                            .is_none()
                    );
                    db.execute_raw(Statement::from_sql_and_values(
                        backend.db_backend(),
                        format!("UPDATE module_static_native_drain_authorizations SET decision_expires_at = {}", backend.placeholder(1)),
                        vec![backend.datetime_value(intent.expires_at)],
                    )).await.unwrap();
                    // A controller built before the expiry field would try
                    // to write an overlong window. The DB must reject it too.
                    assert!(db.execute_raw(Statement::from_sql_and_values(
                        backend.db_backend(),
                        format!("UPDATE module_static_native_drain_authorizations SET dispatch_key = {}, dispatch_actor_id = {}, dispatch_expires_at = {}",
                            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)),
                        vec![
                            backend.uuid_value(dispatch.dispatch_key),
                            backend.uuid_value(dispatch.actor_id),
                            backend.datetime_value(intent.expires_at + chrono::Duration::seconds(1)),
                        ],
                    )).await.is_err());
                    let issued = service
                        .claim_native_drain(dispatch.clone())
                        .await
                        .unwrap()
                        .unwrap();
                    assert!(issued.expires_at <= intent.expires_at);
                    assert!(issued.remaining_window().is_some());
                    let remaining = (intent.expires_at - Utc::now())
                        .to_std()
                        .unwrap_or_default()
                        + std::time::Duration::from_millis(100);
                    tokio::time::sleep(remaining).await;
                    assert!(
                        service
                            .claim_native_drain(dispatch.clone())
                            .await
                            .unwrap()
                            .is_none()
                    );
                    assert!(
                        service
                            .claim_native_drain(ModuleStaticNativeDrainClaimCommand {
                                dispatch_key: Uuid::new_v4(),
                                ..dispatch.clone()
                            })
                            .await
                            .unwrap()
                            .is_none()
                    );
                    // Expiry revokes the right to start stopping, not the
                    // ability to record the exact clean exit already attested.
                    drain.context.actor_id = dispatch.actor_id;
                    drain.context.idempotency_key = dispatch.dispatch_key;
                    let stopped = service
                        .record_attested_native_predecessor_drain(drain)
                        .await
                        .unwrap();
                    assert_eq!(stopped.predecessor_rollout_id, lease.rollout.rollout_id);
                    return;
                }
                assert!(matches!(
                    service
                        .record_attested_native_predecessor_drain(drain.clone())
                        .await,
                    Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
                ));
                assert!(
                    service
                        .claim_native_drain(ModuleStaticNativeDrainClaimCommand {
                            node_id: "other-node".into(),
                            ..dispatch.clone()
                        })
                        .await
                        .unwrap()
                        .is_none()
                );
                let work = service
                    .claim_native_drain(dispatch.clone())
                    .await
                    .unwrap()
                    .unwrap();
                assert!(work.remaining_window().is_some());
                assert!(work.predecessor.assignments[0].active_claim_id.is_none());
                assert!(work.predecessor.assignments[0].health_evidence.is_none());
                let replay = service
                    .claim_native_drain(dispatch.clone())
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(replay.expires_at, work.expires_at);
                assert!(
                    service
                        .claim_native_drain(ModuleStaticNativeDrainClaimCommand {
                            dispatch_key: Uuid::new_v4(),
                            ..dispatch.clone()
                        })
                        .await
                        .unwrap()
                        .is_none()
                );
                assert!(
                    service
                        .claim_native_drain(ModuleStaticNativeDrainClaimCommand {
                            actor_id: Uuid::new_v4(),
                            ..dispatch.clone()
                        })
                        .await
                        .unwrap()
                        .is_none()
                );
                drain.context.actor_id = dispatch.actor_id;
                drain.context.idempotency_key = dispatch.dispatch_key;
                let mut wrong_context = drain.clone();
                wrong_context.context.correlation_id = Uuid::new_v4();
                assert!(matches!(
                    service
                        .record_attested_native_predecessor_drain(wrong_context.clone())
                        .await,
                    Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
                ));
                let mut wrong_intent_context = intent.clone();
                wrong_intent_context.context.trace_id = "different-drain-trace".into();
                assert!(matches!(
                    gate.authorize_native_drain(wrong_intent_context).await,
                    Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
                ));
                let mut changed = intent.clone();
                changed.context.idempotency_key = Uuid::new_v4();
                assert!(matches!(
                    gate.authorize_native_drain(changed).await,
                    Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
                ));
                assert!(
                    service
                        .heartbeat_assignment(heartbeat.clone())
                        .await
                        .unwrap()
                        .remaining_window()
                        .is_some()
                );
                assert!(
                    service
                        .claim_assignment(claim_command.clone())
                        .await
                        .unwrap()
                        .is_none()
                );

                if scenario == "epoch-changed" {
                    crate::SeaOrmSecurityEpochStore::advance(
                        db,
                        "fixture policy changed",
                        Utc::now(),
                    )
                    .await
                    .unwrap();
                    assert!(matches!(
                        gate.authorize_native_drain(intent).await,
                        Err(ModuleStaticDistributionRolloutError::StaleRollout)
                    ));
                    assert!(matches!(
                        service
                            .record_attested_native_predecessor_drain(drain)
                            .await,
                        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
                    ));
                    assert!(
                        service
                            .claim_native_drain(dispatch)
                            .await
                            .unwrap()
                            .is_none()
                    );
                    assert!(service.heartbeat_assignment(heartbeat).await.is_ok());
                    assert_eq!(load_rollout_state(db, false).await.unwrap(), state);
                    return;
                }
                assert!(
                    gate.inspect_native_launch_plan(rollout_id, &claim_command.node_id)
                        .await
                        .is_err()
                );
                let changed_actor = ModuleStaticNativePredecessorDrainCommand {
                    context: ModuleCommandContext {
                        actor_id: Uuid::new_v4(),
                        ..drain.context.clone()
                    },
                    ..drain.clone()
                };
                assert!(matches!(
                    service
                        .record_attested_native_predecessor_drain(changed_actor)
                        .await,
                    Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
                ));
                // The owner cannot issue a fresh lease after the first dispatch
                // expires; valid proof of an already started stop may arrive later.
                db.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!("UPDATE module_static_native_drain_authorizations SET dispatch_expires_at = {} WHERE rollout_id = {}",
                        backend.placeholder(1), backend.placeholder(2)),
                    vec![backend.datetime_value(Utc::now() - chrono::Duration::seconds(2)), backend.uuid_value(rollout_id)],
                )).await.unwrap();
                assert!(
                    service
                        .claim_native_drain(dispatch.clone())
                        .await
                        .unwrap()
                        .is_none()
                );
                assert!(
                    service
                        .claim_native_drain(ModuleStaticNativeDrainClaimCommand {
                            dispatch_key: Uuid::new_v4(),
                            ..dispatch
                        })
                        .await
                        .unwrap()
                        .is_none()
                );
                let receipt = service
                    .record_attested_native_predecessor_drain(drain.clone())
                    .await
                    .unwrap();
                assert!(matches!(
                    service
                        .record_attested_native_predecessor_drain(wrong_context)
                        .await,
                    Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
                ));
                assert_eq!(
                    service
                        .record_attested_native_predecessor_drain(drain)
                        .await
                        .unwrap(),
                    receipt
                );
                assert_eq!(load_rollout_state(db, false).await.unwrap(), state);
                verify_launch_gate(
                    db,
                    &gate,
                    &intent.context,
                    rollout_id,
                    &claim_command.node_id,
                    &receipt,
                    boot,
                    scenario,
                )
                .await;
                let after = load_rollout_state(db, false).await.unwrap();
                let expected = if matches!(scenario, "workers-active" | "workers-active-recovery") {
                    let recovery_id = after.desired_id.expect("expected staged Recovery");
                    assert_ne!(recovery_id, rollout_id);
                    let recovery = load_rollout(db, recovery_id, false).await.unwrap();
                    assert_eq!(
                        recovery.transition_kind,
                        ModuleStaticDistributionTransitionKind::Recovery
                    );
                    assert_eq!(recovery.predecessor_rollout_id, Some(rollout_id));
                    if scenario == "workers-active-recovery" {
                        assert_eq!(
                            recovery.status,
                            ModuleStaticDistributionRolloutStatus::Converged
                        );
                        ModuleDesiredObservedState {
                            revision: state.revision + 3,
                            desired_id: Some(recovery_id),
                            observed_id: Some(recovery_id),
                        }
                    } else {
                        ModuleDesiredObservedState {
                            revision: state.revision + 2,
                            desired_id: Some(recovery_id),
                            observed_id: Some(rollout_id),
                        }
                    }
                } else if scenario.starts_with("workers-active")
                    || (scenario == "serving-active-pipe" && boot.is_some())
                    || (scenario == "stock-agent-paused" && stock_activation::with_agent_cutover())
                {
                    ModuleDesiredObservedState {
                        revision: state.revision + 1,
                        desired_id: Some(rollout_id),
                        observed_id: Some(rollout_id),
                    }
                } else {
                    state
                };
                assert_eq!(after, expected);
            } else {
                let failed = service
                    .report_assignment(report_from(lease, ModuleReconciliationPhase::Failed))
                    .await
                    .unwrap();
                assert_eq!(
                    failed.rollout_status,
                    ModuleStaticDistributionRolloutStatus::Degraded
                );
                let state = load_rollout_state(db, false).await.unwrap();
                assert_eq!(state.observed_id, None);
                assert_eq!(state.desired_id, Some(rollout_id));
                let invalidated = load_rollout(db, rollout_id, false).await.unwrap();
                assert_eq!(
                    invalidated.status,
                    ModuleStaticDistributionRolloutStatus::Failed
                );
                assert_eq!(
                    invalidated.failure.unwrap().code,
                    "serving_predecessor_unhealthy"
                );
            }
            assert!(matches!(
                service.heartbeat_assignment(heartbeat).await,
                Err(ModuleStaticDistributionRolloutError::ClaimConflict)
            ));
            assert!(
                service
                    .claim_assignment(claim_command.clone())
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }

    async fn verify_launch_gate(
        db: &sea_orm::DatabaseConnection,
        gate: &super::SeaOrmModuleStaticDistributionRolloutService<TestNativeMaintenanceGate, ()>,
        operator: &ModuleCommandContext,
        rollout_id: Uuid,
        node_id: &str,
        drain_receipt: &super::ModuleStaticNativePredecessorDrainReceipt,
        boot: Option<&SuccessorBootFixture>,
        scenario: &str,
    ) {
        use super::*;
        use crate::record_native_launch_boot;
        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        db.execute_unprepared(
            "CREATE TABLE fixture_launch_approvals (plan TEXT, evidence TEXT, actor TEXT)",
        )
        .await
        .unwrap();
        let launch = gate
            .inspect_native_launch_plan(rollout_id, node_id)
            .await
            .unwrap();
        assert_eq!(&launch.drain_receipt, drain_receipt);
        let signed_boot = match boot {
            Some(boot) => Some(boot.prepare_signed_document(db, &launch, operator).await),
            None => None,
        };
        if scenario == "stock-agent-paused" {
            let (fixture, proof) = (boot.unwrap(), signed_boot.as_ref().unwrap());
            let stock = stock_activation::StockActivation::start(db, fixture, proof)
                .await
                .unwrap();
            stock
                .verify_agent_update(db, fixture, proof, &launch, drain_receipt, operator)
                .await;
            stock.stop_controller().await;
            return;
        }
        let mut command = ModuleStaticNativeLaunchAuthorizationCommand {
            rollout_id,
            node_id: node_id.to_owned(),
            expected_launch_plan_digest: launch.launch_plan_digest.clone(),
            signed_evidence_digest: signed_boot
                .as_ref()
                .map(|signed| signed.evidence_digest.clone())
                .unwrap_or_else(|| digest('7')),
            expires_at: Utc::now() + chrono::Duration::seconds(120),
            context: operator.clone(),
        };
        command.context.idempotency_key = Uuid::new_v4();
        let executor = SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
            db.clone(),
            ControlPlaneInfrastructure::default(),
        );
        let dispatch = ModuleStaticNativeLaunchClaimCommand {
            rollout_id,
            signed_evidence_digest: command.signed_evidence_digest.clone(),
            dispatch_key: Uuid::new_v4(),
            node_id: node_id.to_owned(),
            actor_id: Uuid::new_v4(),
        };
        assert!(
            executor
                .claim_native_launch(dispatch.clone())
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            gate.authorize_native_launch(command.clone()).await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO fixture_launch_approvals VALUES ({}, {}, {})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3)
            ),
            vec![
                command.expected_launch_plan_digest.clone().into(),
                command.signed_evidence_digest.clone().into(),
                command.context.actor_id.to_string().into(),
            ],
        ))
        .await
        .unwrap();
        assert!(matches!(
            gate.authorize_native_launch(ModuleStaticNativeLaunchAuthorizationCommand {
                expires_at: Utc::now() - chrono::Duration::seconds(1),
                ..command.clone()
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        if backend == super::SupportedBackend::Sqlite && scenario == "approved" {
            db.execute_unprepared("CREATE TRIGGER fixture_revoke_launch_authority AFTER INSERT ON module_static_native_launch_authorizations BEGIN DELETE FROM fixture_launch_approvals WHERE plan = NEW.launch_plan_digest; END").await.unwrap();
            assert!(matches!(
                gate.authorize_native_launch(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            assert!(
                executor
                    .claim_native_launch(dispatch.clone())
                    .await
                    .unwrap()
                    .is_none()
            );
            db.execute_unprepared("DROP TRIGGER fixture_revoke_launch_authority")
                .await
                .unwrap();
        }
        assert_eq!(
            gate.authorize_native_launch(command.clone()).await.unwrap(),
            launch
        );
        let mut wrong_launch_context = command.clone();
        wrong_launch_context.context.correlation_id = Uuid::new_v4();
        assert!(matches!(
            gate.authorize_native_launch(wrong_launch_context).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        assert_eq!(
            gate.verify_native_launch_decision(
                rollout_id,
                node_id,
                &command.signed_evidence_digest,
            )
            .await
            .unwrap(),
            launch
        );
        assert!(matches!(
            gate.verify_native_launch_decision(rollout_id, node_id, &digest('8'),)
                .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        assert_eq!(
            gate.authorize_native_launch(command.clone()).await.unwrap(),
            launch
        );
        assert!(
            executor
                .claim_native_launch(ModuleStaticNativeLaunchClaimCommand {
                    signed_evidence_digest: digest('8'),
                    ..dispatch.clone()
                })
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            executor
                .claim_native_launch(ModuleStaticNativeLaunchClaimCommand {
                    node_id: "other-node".into(),
                    ..dispatch.clone()
                })
                .await
                .unwrap()
                .is_none()
        );
        if let (Some(boot), Some(proof)) = (boot, &signed_boot) {
            boot.assert_wrong_database_denied(proof, &launch).await;
        }
        let issued = executor
            .claim_native_launch(dispatch.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(issued.candidate, launch.candidate);
        assert_eq!(issued.drain_receipt, *drain_receipt);
        assert_eq!(
            issued.signed_evidence_digest,
            command.signed_evidence_digest
        );
        assert!(issued.remaining_window().is_some());
        assert_eq!(
            executor
                .claim_native_launch(dispatch.clone())
                .await
                .unwrap()
                .unwrap()
                .expires_at,
            issued.expires_at
        );
        assert!(
            executor
                .claim_native_launch(ModuleStaticNativeLaunchClaimCommand {
                    actor_id: Uuid::new_v4(),
                    ..dispatch.clone()
                })
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            executor
                .claim_native_launch(ModuleStaticNativeLaunchClaimCommand {
                    dispatch_key: Uuid::new_v4(),
                    ..dispatch.clone()
                })
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            executor
                .claim_assignment(ModuleStaticDistributionAssignmentClaimCommand {
                    node_id: node_id.to_owned(),
                    agent_id: "launch-executor".into(),
                })
                .await
                .unwrap()
                .is_none()
        );

        if let (Some(boot), Some(proof)) = (boot, &signed_boot) {
            boot.assert_exact_process_confirms_worker_admission(
                proof, &issued, db, gate, operator, scenario,
            )
            .await;
            let replay = record_native_launch_boot(
                db,
                ModuleStaticNativeLaunchBootCommand {
                    rollout_id,
                    node_id: node_id.to_owned(),
                    dispatch_key: dispatch.dispatch_key,
                    signed_evidence_digest: command.signed_evidence_digest.clone(),
                    process_id: 42,
                },
                |_| panic!("consumed dispatch must not accept a second PID"),
            )
            .await;
            if matches!(
                scenario,
                "revoked-pipe" | "serving-revoked-pipe" | "serving-active-pipe"
            ) {
                assert!(
                    matches!(
                        replay,
                        Err(ModuleStaticDistributionRolloutError::StaleRollout)
                    ),
                    "a changed owner state must invalidate the pre-activation launch plan, got {replay:?}"
                );
            } else {
                assert!(
                    matches!(
                        replay,
                        Err(ModuleStaticDistributionRolloutError::ClaimConflict)
                    ),
                    "the consumed launch must not start another PID, got {replay:?}"
                );
            }

            assert!(
                executor
                    .claim_native_launch(dispatch.clone())
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(
                executor
                    .claim_assignment(ModuleStaticDistributionAssignmentClaimCommand {
                        node_id: node_id.to_owned(),
                        agent_id: "launch-executor".into(),
                    })
                    .await
                    .unwrap()
                    .is_none()
            );
            return;
        }
        let probe = ModuleStaticNativeLaunchBootCommand {
            rollout_id,
            node_id: node_id.to_owned(),
            dispatch_key: Uuid::new_v4(),
            signed_evidence_digest: command.signed_evidence_digest.clone(),
            process_id: 42,
        };
        assert!(matches!(
            record_native_launch_boot(db, probe.clone(), |_| panic!("wrong key cannot verify"))
                .await,
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        ));
        let exact = ModuleStaticNativeLaunchBootCommand {
            dispatch_key: dispatch.dispatch_key,
            ..probe
        };
        assert!(matches!(
            record_native_launch_boot(db, exact.clone(), |_| Err(
                ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "fixture verifier rejected".into()
                )
            ))
            .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        if scenario.starts_with("workers") {
            let pending = ModuleStaticNativeLaunchBootReceipt {
                rollout_id,
                node_id: node_id.to_owned(),
                dispatch_key: exact.dispatch_key,
                signed_evidence_digest: exact.signed_evidence_digest.clone(),
                artifact_digest: issued.candidate_artifact_digest.clone(),
                process_id: exact.process_id,
            };
            assert!(matches!(
                gate.inspect_native_worker_plan(&pending).await,
                Err(ModuleStaticDistributionRolloutError::ClaimConflict)
            ));
            let boot = record_native_launch_boot(db, exact, |_| Ok(()))
                .await
                .unwrap();
            assert_eq!(boot, pending);
            verify_worker_gate(db, gate, operator, boot, dispatch.actor_id, scenario).await;
            assert!(
                executor
                    .claim_assignment(ModuleStaticDistributionAssignmentClaimCommand {
                        node_id: node_id.to_owned(),
                        agent_id: "launch-executor".into(),
                    })
                    .await
                    .unwrap()
                    .is_none()
            );
            return;
        }
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("UPDATE module_static_native_launch_authorizations SET dispatch_expires_at = {} WHERE rollout_id = {}",
                backend.placeholder(1), backend.placeholder(2)),
            vec![backend.datetime_value(Utc::now() - chrono::Duration::seconds(1)), backend.uuid_value(rollout_id)],
        )).await.unwrap();
        assert!(
            executor
                .claim_native_launch(dispatch.clone())
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            executor
                .claim_native_launch(ModuleStaticNativeLaunchClaimCommand {
                    dispatch_key: Uuid::new_v4(),
                    ..dispatch.clone()
                })
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            record_native_launch_boot(db, exact, |_| Ok(())).await,
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        ));
        let mut duplicate = command.clone();
        duplicate.context.idempotency_key = Uuid::new_v4();
        assert!(matches!(
            gate.authorize_native_launch(duplicate).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        crate::SeaOrmSecurityEpochStore::advance(
            db,
            "fixture launch authority preempted",
            Utc::now(),
        )
        .await
        .unwrap();
        assert!(matches!(
            gate.authorize_native_launch(command).await,
            Err(ModuleStaticDistributionRolloutError::StaleRollout)
        ));
        assert!(
            executor
                .claim_native_launch(dispatch)
                .await
                .unwrap()
                .is_none()
        );
    }

    async fn verify_worker_gate(
        db: &sea_orm::DatabaseConnection,
        gate: &super::SeaOrmModuleStaticDistributionRolloutService<TestNativeMaintenanceGate, ()>,
        operator: &ModuleCommandContext,
        boot: super::ModuleStaticNativeLaunchBootReceipt,
        executor_actor_id: Uuid,
        scenario: &str,
    ) {
        use super::*;
        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        db.execute_unprepared(
            "CREATE TABLE fixture_worker_approvals (plan TEXT, evidence TEXT, actor TEXT)",
        )
        .await
        .unwrap();
        let plan = gate.inspect_native_worker_plan(&boot).await.unwrap();
        let (resolved, expires_at) = gate
            .inspect_current_native_worker_plan(boot.rollout_id, &boot.node_id)
            .await
            .unwrap();
        assert_eq!(resolved, plan);
        assert!(expires_at > Utc::now());
        assert!(
            gate.inspect_current_native_worker_plan(boot.rollout_id, "other-node")
                .await
                .is_err()
        );
        assert_eq!(plan.executor_actor_id, executor_actor_id);
        let mut command = ModuleStaticNativeWorkerAuthorizationCommand {
            boot: boot.clone(),
            expected_plan_digest: plan.plan_digest.clone(),
            worker_evidence_digest: digest('9'),
            expires_at: Utc::now() + chrono::Duration::seconds(20),
            context: operator.clone(),
        };
        command.context.idempotency_key = Uuid::new_v4();
        let consume = ModuleStaticNativeWorkerConsumeCommand {
            boot,
            admission_key: command.context.idempotency_key,
            worker_evidence_digest: command.worker_evidence_digest.clone(),
        };
        assert!(matches!(
            consume_native_worker_admission(db, consume.clone(), |_| {
                panic!("confirmed PID alone is not worker authority")
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        assert!(matches!(
            gate.authorize_native_workers(command.clone()).await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO fixture_worker_approvals VALUES ({}, {}, {})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3)
            ),
            vec![
                plan.plan_digest.clone().into(),
                command.worker_evidence_digest.clone().into(),
                command.context.actor_id.to_string().into(),
            ],
        ))
        .await
        .unwrap();
        assert!(matches!(
            gate.authorize_native_workers(ModuleStaticNativeWorkerAuthorizationCommand {
                worker_evidence_digest: command.boot.signed_evidence_digest.clone(),
                ..command.clone()
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::InvalidCommand)
        ));
        assert!(matches!(
            gate.authorize_native_workers(ModuleStaticNativeWorkerAuthorizationCommand {
                expires_at: Utc::now() + chrono::Duration::minutes(1),
                ..command.clone()
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        if backend == SupportedBackend::Sqlite && scenario == "workers" {
            db.execute_unprepared("CREATE TRIGGER fixture_revoke_worker_authority AFTER INSERT ON module_static_native_worker_admissions BEGIN DELETE FROM fixture_worker_approvals WHERE plan = NEW.plan_digest; END").await.unwrap();
            assert!(matches!(
                gate.authorize_native_workers(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            db.execute_unprepared("DROP TRIGGER fixture_revoke_worker_authority")
                .await
                .unwrap();
            db.execute_unprepared("CREATE TRIGGER fixture_rewrite_worker_receipt AFTER INSERT ON module_static_native_worker_admissions BEGIN UPDATE module_static_native_worker_admissions SET trace_id = 'altered-receipt' WHERE rollout_id = NEW.rollout_id; END").await.unwrap();
            assert!(matches!(
                gate.authorize_native_workers(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
            ));
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_worker_receipt")
                .await
                .unwrap();
        }
        assert_eq!(
            gate.authorize_native_workers(command.clone())
                .await
                .unwrap(),
            plan
        );
        let mut altered_context = command.clone();
        altered_context.context.trace_id = "different-trace".into();
        assert!(matches!(
            gate.authorize_native_workers(altered_context).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        assert_eq!(
            gate.authorize_native_workers(command.clone())
                .await
                .unwrap(),
            plan
        );
        let mut changed = command.clone();
        changed.context.idempotency_key = Uuid::new_v4();
        assert!(matches!(
            gate.authorize_native_workers(changed).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        assert!(matches!(
            consume_native_worker_admission(
                db,
                ModuleStaticNativeWorkerConsumeCommand {
                    boot: ModuleStaticNativeLaunchBootReceipt {
                        process_id: 43,
                        ..consume.boot.clone()
                    },
                    ..consume.clone()
                },
                |_| panic!("wrong PID cannot reach the host verifier")
            )
            .await,
            Err(ModuleStaticDistributionRolloutError::ClaimConflict)
        ));
        assert!(matches!(
            consume_native_worker_admission(
                db,
                ModuleStaticNativeWorkerConsumeCommand {
                    worker_evidence_digest: digest('a'),
                    ..consume.clone()
                },
                |_| panic!("wrong worker evidence cannot reach the host verifier")
            )
            .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        assert!(matches!(
            consume_native_worker_admission(
                db,
                ModuleStaticNativeWorkerConsumeCommand {
                    admission_key: Uuid::new_v4(),
                    ..consume.clone()
                },
                |_| panic!("wrong admission key cannot reach the host verifier")
            )
            .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));

        if scenario == "workers-stale" {
            crate::SeaOrmSecurityEpochStore::advance(
                db,
                "fixture worker approval revoked",
                Utc::now(),
            )
            .await
            .unwrap();
            assert!(matches!(
                consume_native_worker_admission(db, consume, |_| {
                    panic!("stale epoch cannot reach the host verifier")
                })
                .await,
                Err(ModuleStaticDistributionRolloutError::StaleRollout)
            ));
            return;
        }
        if scenario == "workers-expired" {
            let old = Utc::now() - chrono::Duration::seconds(10);
            db.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_static_native_worker_admissions SET authorized_at = {},
                    expires_at = {} WHERE rollout_id = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3)
                ),
                vec![
                    backend.datetime_value(old - chrono::Duration::seconds(1)),
                    backend.datetime_value(old),
                    backend.uuid_value(consume.boot.rollout_id),
                ],
            ))
            .await
            .unwrap();
            assert!(matches!(
                consume_native_worker_admission(db, consume, |_| {
                    panic!("expired approval cannot reach the host verifier")
                })
                .await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            return;
        }

        let mut observation = ModuleStaticNativeReadinessObservation {
            boot: consume.boot.clone(),
            worker_admission_key: consume.admission_key,
            loopback_port: 5150,
            checked_at: Utc::now(),
            status: ModuleStaticNativeReadinessStatus::Ok,
            response_digest: digest('a'),
        };
        assert!(matches!(
            gate.inspect_native_traffic_plan(&observation).await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        assert!(matches!(
            consume_native_worker_admission(db, consume.clone(), |_| {
                Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch)
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch)
        ));
        if backend == SupportedBackend::Sqlite && scenario == "workers" {
            db.execute_unprepared(&format!("CREATE TRIGGER fixture_rewrite_worker_consume AFTER UPDATE OF consumed_at ON module_static_native_worker_admissions BEGIN UPDATE module_static_native_worker_admissions SET evidence_digest = '{}' WHERE rollout_id = NEW.rollout_id; END", digest('f'))).await.unwrap();
            assert!(matches!(
                consume_native_worker_admission(db, consume.clone(), |_| Ok(())).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_worker_consume")
                .await
                .unwrap();
        }
        assert_eq!(
            consume_native_worker_admission(db, consume.clone(), |owner| {
                assert_eq!(&plan, owner);
                Ok(())
            })
            .await
            .unwrap(),
            plan
        );
        assert_eq!(gate.authorize_native_workers(command).await.unwrap(), plan);
        assert!(matches!(
            consume_native_worker_admission(db, consume, |_| {
                panic!("a replay cannot consume the same worker approval")
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        let tx = db.begin().await.unwrap();
        observation.checked_at = rollout_lease_database_now(&tx).await.unwrap();
        tx.commit().await.unwrap();
        verify_traffic_gate(db, gate, operator, observation, scenario).await;
    }

    async fn verify_traffic_gate(
        db: &sea_orm::DatabaseConnection,
        gate: &super::SeaOrmModuleStaticDistributionRolloutService<TestNativeMaintenanceGate, ()>,
        operator: &ModuleCommandContext,
        observation: super::ModuleStaticNativeReadinessObservation,
        scenario: &str,
    ) {
        use super::*;
        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        db.execute_unprepared(
            "CREATE TABLE fixture_traffic_approvals (plan TEXT, attestation TEXT, operator TEXT)",
        )
        .await
        .unwrap();
        let plan = gate
            .inspect_native_traffic_plan(&observation)
            .await
            .unwrap();
        let mut context = operator.clone();
        context.idempotency_key = Uuid::new_v4();
        let command = ModuleStaticNativeTrafficAuthorizationCommand {
            expected_plan_digest: plan.plan_digest.clone(),
            // Keep the real short-lived gate inside its ten-second contract,
            // with enough margin for sequential negative/replay DB checks.
            expires_at: observation.checked_at + chrono::Duration::seconds(5),
            readiness: observation.clone(),
            attestation_digest: digest('c'),
            context,
        };
        assert!(matches!(
            gate.authorize_native_traffic(command.clone()).await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        for checked_at in [
            observation.checked_at - chrono::Duration::seconds(21),
            observation.checked_at + chrono::Duration::seconds(1),
        ] {
            assert!(matches!(
                gate.inspect_native_traffic_plan(&ModuleStaticNativeReadinessObservation {
                    checked_at,
                    ..observation.clone()
                })
                .await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
        }
        assert!(matches!(
            gate.inspect_native_traffic_plan(&ModuleStaticNativeReadinessObservation {
                worker_admission_key: Uuid::new_v4(),
                ..observation.clone()
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO fixture_traffic_approvals VALUES ({}, {}, {})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3)
            ),
            vec![
                plan.plan_digest.clone().into(),
                command.attestation_digest.clone().into(),
                command.context.actor_id.to_string().into(),
            ],
        ))
        .await
        .unwrap();
        assert!(matches!(
            gate.authorize_native_traffic(ModuleStaticNativeTrafficAuthorizationCommand {
                readiness: ModuleStaticNativeReadinessObservation {
                    loopback_port: 5151,
                    ..observation.clone()
                },
                ..command.clone()
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::StaleRollout)
        ));
        assert!(matches!(
            gate.authorize_native_traffic(ModuleStaticNativeTrafficAuthorizationCommand {
                expires_at: observation.checked_at + chrono::Duration::seconds(12),
                ..command.clone()
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        if backend == SupportedBackend::Sqlite && scenario == "workers" {
            db.execute_unprepared("CREATE TRIGGER fixture_revoke_traffic_authority AFTER INSERT ON module_static_native_traffic_authorizations BEGIN DELETE FROM fixture_traffic_approvals WHERE plan = NEW.plan_digest; END").await.unwrap();
            assert!(matches!(
                gate.authorize_native_traffic(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            db.execute_unprepared("DROP TRIGGER fixture_revoke_traffic_authority")
                .await
                .unwrap();
            db.execute_unprepared("CREATE TRIGGER fixture_rewrite_traffic_receipt AFTER INSERT ON module_static_native_traffic_authorizations BEGIN UPDATE module_static_native_traffic_authorizations SET trace_id = 'altered-receipt' WHERE rollout_id = NEW.rollout_id; END").await.unwrap();
            assert!(matches!(
                gate.authorize_native_traffic(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
            ));
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_traffic_receipt")
                .await
                .unwrap();
        }
        assert_eq!(
            gate.authorize_native_traffic(command.clone())
                .await
                .unwrap(),
            plan
        );
        let mut altered_context = command.clone();
        altered_context.context.trace_id = "different-trace".into();
        assert!(matches!(
            gate.authorize_native_traffic(altered_context).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        assert_eq!(
            gate.authorize_native_traffic(command.clone())
                .await
                .unwrap(),
            plan
        );
        let consume = ModuleStaticNativeTrafficCommand {
            boot: observation.boot.clone(),
            worker_admission_key: observation.worker_admission_key,
            decision_key: command.context.idempotency_key,
            attestation_digest: command.attestation_digest.clone(),
            loopback_port: observation.loopback_port,
        };
        assert!(revalidate_native_traffic(db, &consume).await.is_err());
        assert!(
            gate.inspect_native_ingress_plan(&consume, 5160)
                .await
                .is_err()
        );
        assert!(matches!(
            consume_native_traffic(
                db,
                &ModuleStaticNativeTrafficCommand {
                    loopback_port: 5151,
                    ..consume.clone()
                }
            )
            .await,
            Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch)
        ));
        if backend == SupportedBackend::Sqlite && scenario == "workers" {
            db.execute_unprepared(&format!("CREATE TRIGGER fixture_rewrite_traffic_consume AFTER UPDATE OF consumed_at ON module_static_native_traffic_authorizations BEGIN UPDATE module_static_native_traffic_authorizations SET attestation_digest = '{}' WHERE rollout_id = NEW.rollout_id; END", digest('f'))).await.unwrap();
            assert!(matches!(
                consume_native_traffic(db, &consume).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_traffic_consume")
                .await
                .unwrap();
        }
        let window = consume_native_traffic(db, &consume).await.unwrap();
        assert!(window.remaining_window().is_some());
        assert!(consume_native_traffic(db, &consume).await.is_err());
        assert_eq!(
            revalidate_native_traffic(db, &consume)
                .await
                .unwrap()
                .expires_at,
            window.expires_at
        );
        assert!(matches!(
            gate.authorize_native_traffic(ModuleStaticNativeTrafficAuthorizationCommand {
                expires_at: command.expires_at + chrono::Duration::seconds(1),
                ..command.clone()
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        let (ingress_claim, ingress_observation, receipt) = verify_ingress_gate(
            db,
            gate,
            operator,
            consume.clone(),
            window.expires_at,
            scenario,
        )
        .await;
        let serving = verify_serving_gate(
            db,
            gate,
            operator,
            &consume,
            ingress_claim.clone(),
            ingress_observation.clone(),
            receipt,
            window.expires_at,
            scenario,
        )
        .await;
        if scenario.starts_with("workers-active") {
            verify_activation_cutover(db, gate, operator, &serving).await;
            if scenario == "workers-active-expired" {
                let remaining = (serving.expires_at - Utc::now())
                    .to_std()
                    .unwrap_or_default();
                tokio::time::sleep(remaining + std::time::Duration::from_millis(50)).await;
            } else {
                verify_recovery_preparation_keeps_serving(
                    db,
                    operator,
                    &serving,
                    ingress_observation.observation,
                    scenario == "workers-active-recovery",
                )
                .await;
                crate::SeaOrmSecurityEpochStore::advance(
                    db,
                    "revoke activated serving fixture",
                    Utc::now(),
                )
                .await
                .unwrap();
            }
            assert!(
                verify_native_serving_lease(
                    db,
                    &consume.boot,
                    consume.loopback_port,
                    serving.lease_key
                )
                .await
                .is_err()
            );
            let snapshot = db.begin().await.unwrap();
            let rollout = load_rollout(&snapshot, consume.boot.rollout_id, false)
                .await
                .unwrap();
            assert!(
                !super::native_activation::has_current_activation_or_legacy_observation(
                    &snapshot,
                    &rollout,
                    load_rollout_state(&snapshot, false).await.unwrap(),
                    load_release_state(&snapshot, false).await.unwrap(),
                )
                .await
                .unwrap()
            );
            snapshot.rollback().await.unwrap();
            assert!(
                gate.inspect_native_launch_plan(consume.boot.rollout_id, &consume.boot.node_id)
                    .await
                    .is_err(),
                "activation cannot reopen the staged launch gate"
            );
            return;
        }
        crate::SeaOrmSecurityEpochStore::advance(
            db,
            "fixture traffic approval revoked",
            Utc::now(),
        )
        .await
        .unwrap();
        let executor = SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
            db.clone(),
            ControlPlaneInfrastructure::default(),
        );
        assert!(
            executor
                .claim_native_ingress(ingress_claim)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            executor
                .record_native_ingress(ingress_observation)
                .await
                .is_err()
        );
        assert!(matches!(
            gate.authorize_native_traffic(command).await,
            Err(ModuleStaticDistributionRolloutError::StaleRollout)
        ));
        assert!(matches!(
            revalidate_native_traffic(db, &consume).await,
            Err(ModuleStaticDistributionRolloutError::StaleRollout)
        ));
        assert!(matches!(
            verify_native_serving_lease(
                db,
                &consume.boot,
                consume.loopback_port,
                serving.lease_key
            )
            .await,
            Err(ModuleStaticDistributionRolloutError::StaleRollout)
        ));
    }

    async fn verify_ingress_gate(
        db: &sea_orm::DatabaseConnection,
        gate: &super::SeaOrmModuleStaticDistributionRolloutService<TestNativeMaintenanceGate, ()>,
        operator: &ModuleCommandContext,
        traffic: super::ModuleStaticNativeTrafficCommand,
        traffic_expiry: chrono::DateTime<Utc>,
        scenario: &str,
    ) -> (
        super::ModuleStaticNativeIngressClaimCommand,
        super::ModuleStaticNativeIngressObservationCommand,
        super::ModuleStaticNativeIngressObservationReceipt,
    ) {
        use super::*;
        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        db.execute_unprepared(
            "CREATE TABLE fixture_ingress_approvals (plan TEXT, proof TEXT, actor TEXT)",
        )
        .await
        .unwrap();
        assert!(matches!(
            gate.inspect_native_ingress_plan(&traffic, traffic.loopback_port)
                .await,
            Err(ModuleStaticDistributionRolloutError::InvalidCommand)
        ));
        let plan = gate
            .inspect_native_ingress_plan(&traffic, 5160)
            .await
            .unwrap();
        let mut command = ModuleStaticNativeIngressAuthorizationCommand {
            ingress_port: plan.ingress_port,
            expected_plan_digest: plan.plan_digest.clone(),
            evidence_digest: digest('d'),
            expires_at: traffic_expiry - chrono::Duration::seconds(1),
            traffic: traffic.clone(),
            context: operator.clone(),
        };
        command.context.idempotency_key = Uuid::new_v4();
        let claim = ModuleStaticNativeIngressClaimCommand {
            rollout_id: traffic.boot.rollout_id,
            publication_key: command.context.idempotency_key,
            dispatch_key: Uuid::new_v4(),
            node_id: traffic.boot.node_id.clone(),
            actor_id: plan.traffic.workers.executor_actor_id,
        };
        let executor = SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
            db.clone(),
            ControlPlaneInfrastructure::default(),
        );
        assert!(
            executor
                .claim_native_ingress(claim.clone())
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            gate.authorize_native_ingress(command.clone()).await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO fixture_ingress_approvals VALUES ({}, {}, {})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3)
            ),
            vec![
                plan.plan_digest.clone().into(),
                command.evidence_digest.clone().into(),
                operator.actor_id.to_string().into(),
            ],
        ))
        .await
        .unwrap();
        assert!(matches!(
            gate.authorize_native_ingress(ModuleStaticNativeIngressAuthorizationCommand {
                expires_at: traffic_expiry + chrono::Duration::seconds(1),
                ..command.clone()
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        assert!(matches!(
            gate.authorize_native_ingress(ModuleStaticNativeIngressAuthorizationCommand {
                ingress_port: 5161,
                ..command.clone()
            })
            .await,
            Err(ModuleStaticDistributionRolloutError::StaleRollout)
        ));
        if backend == SupportedBackend::Sqlite && scenario == "workers" {
            db.execute_unprepared("CREATE TRIGGER fixture_revoke_ingress_authority AFTER INSERT ON module_static_native_ingress_authorizations BEGIN DELETE FROM fixture_ingress_approvals WHERE plan = NEW.plan_digest; END").await.unwrap();
            assert!(matches!(
                gate.authorize_native_ingress(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            db.execute_unprepared("DROP TRIGGER fixture_revoke_ingress_authority")
                .await
                .unwrap();
            db.execute_unprepared("CREATE TRIGGER fixture_rewrite_ingress_receipt AFTER INSERT ON module_static_native_ingress_authorizations BEGIN UPDATE module_static_native_ingress_authorizations SET trace_id = 'altered-receipt' WHERE rollout_id = NEW.rollout_id; END").await.unwrap();
            assert!(matches!(
                gate.authorize_native_ingress(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
            ));
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_ingress_receipt")
                .await
                .unwrap();
        }
        assert_eq!(
            gate.authorize_native_ingress(command.clone())
                .await
                .unwrap(),
            plan
        );
        let mut altered_context = command.clone();
        altered_context.context.trace_id = "different-trace".into();
        assert!(matches!(
            gate.authorize_native_ingress(altered_context).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        assert_eq!(gate.authorize_native_ingress(command).await.unwrap(), plan);
        for swapped in [
            ModuleStaticNativeIngressClaimCommand {
                actor_id: Uuid::new_v4(),
                ..claim.clone()
            },
            ModuleStaticNativeIngressClaimCommand {
                node_id: "different-node".into(),
                ..claim.clone()
            },
        ] {
            assert!(
                executor
                    .claim_native_ingress(swapped)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        let observation = ModuleStaticNativeIngressObservationCommand {
            observation: ModuleStaticNativeIngressObservation {
                rollout_id: claim.rollout_id,
                publication_key: claim.publication_key,
                dispatch_key: claim.dispatch_key,
                process_id: traffic.boot.process_id,
                ingress_port: 5160,
                backend_port: traffic.loopback_port,
                checked_at: Utc::now() - chrono::Duration::seconds(1),
                serving_body_digest: digest('a'),
                readiness_body_digest: digest('b'),
                readiness_status: ModuleStaticNativeReadinessStatus::Ok,
            },
            actor_id: claim.actor_id,
            node_id: claim.node_id.clone(),
        };
        assert!(
            executor
                .record_native_ingress(observation.clone())
                .await
                .is_err()
        );
        assert!(
            executor
                .claim_native_recovery_ingress(claim.clone())
                .await
                .unwrap()
                .is_none(),
            "Recovery cannot claim an Update publication"
        );
        if backend == SupportedBackend::Sqlite && scenario == "workers" {
            db.execute_unprepared(&format!("CREATE TRIGGER fixture_rewrite_ingress_dispatch AFTER UPDATE OF dispatch_key ON module_static_native_ingress_authorizations BEGIN UPDATE module_static_native_ingress_authorizations SET dispatch_key = '{}' WHERE rollout_id = NEW.rollout_id; END", Uuid::new_v4())).await.unwrap();
            assert!(matches!(
                executor.claim_native_ingress(claim.clone()).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_ingress_dispatch")
                .await
                .unwrap();
        }
        let first = executor
            .claim_native_ingress(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.ingress_port, 5160);
        assert_eq!(first.backend_port, traffic.loopback_port);
        assert_eq!(first.traffic_decision_key, traffic.decision_key);
        assert_eq!(first.boot, traffic.boot);
        assert_eq!(
            first.expires_at,
            traffic_expiry - chrono::Duration::seconds(1)
        );
        assert_eq!(
            executor
                .claim_native_ingress(claim.clone())
                .await
                .unwrap()
                .unwrap()
                .expires_at,
            first.expires_at
        );
        assert!(
            executor
                .claim_native_ingress(ModuleStaticNativeIngressClaimCommand {
                    dispatch_key: Uuid::new_v4(),
                    ..claim.clone()
                })
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            executor
                .record_native_ingress(observation.clone())
                .await
                .is_err(),
            "a probe sampled before dispatch is not evidence"
        );
        let mut observation = observation;
        let tx = db.begin().await.unwrap();
        observation.observation.checked_at = rollout_lease_database_now(&tx).await.unwrap();
        tx.commit().await.unwrap();
        assert!(
            executor
                .record_native_ingress(ModuleStaticNativeIngressObservationCommand {
                    actor_id: Uuid::new_v4(),
                    ..observation.clone()
                })
                .await
                .is_err()
        );
        assert!(matches!(
            executor
                .record_native_ingress(ModuleStaticNativeIngressObservationCommand {
                    observation: ModuleStaticNativeIngressObservation {
                        process_id: observation.observation.process_id + 1,
                        ..observation.observation.clone()
                    },
                    ..observation.clone()
                })
                .await,
            Err(ModuleStaticDistributionRolloutError::ObservationIdentityMismatch)
        ));
        assert!(
            executor
                .record_native_ingress(ModuleStaticNativeIngressObservationCommand {
                    observation: ModuleStaticNativeIngressObservation {
                        readiness_status: ModuleStaticNativeReadinessStatus::Degraded,
                        ..observation.observation.clone()
                    },
                    ..observation.clone()
                })
                .await
                .is_err(),
            "an unapproved readiness downgrade is not accepted"
        );
        assert!(
            executor
                .record_native_recovery_ingress(observation.clone())
                .await
                .is_err(),
            "Recovery cannot record an Update publication"
        );
        if backend == SupportedBackend::Sqlite && scenario == "workers" {
            db.execute_unprepared("CREATE TRIGGER fixture_rewrite_ingress_observation AFTER INSERT ON module_static_native_ingress_observations BEGIN UPDATE module_static_native_ingress_observations SET observation_json = '{}' WHERE rollout_id = NEW.rollout_id; END").await.unwrap();
            assert!(matches!(
                executor.record_native_ingress(observation.clone()).await,
                Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
            ));
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_ingress_observation")
                .await
                .unwrap();
        }
        let tx = db.begin().await.unwrap();
        observation.observation.checked_at = rollout_lease_database_now(&tx).await.unwrap();
        tx.commit().await.unwrap();
        let receipt = executor
            .record_native_ingress(observation.clone())
            .await
            .unwrap();
        assert_eq!(receipt.dispatch_key, claim.dispatch_key);
        assert_eq!(receipt.valid_until, first.expires_at);
        assert_eq!(
            executor
                .record_native_ingress(observation.clone())
                .await
                .unwrap(),
            receipt
        );
        assert!(matches!(
            executor
                .record_native_ingress(ModuleStaticNativeIngressObservationCommand {
                    observation: ModuleStaticNativeIngressObservation {
                        serving_body_digest: digest('c'),
                        ..observation.observation.clone()
                    },
                    ..observation.clone()
                })
                .await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        (claim, observation, receipt)
    }

    async fn verify_serving_gate(
        db: &sea_orm::DatabaseConnection,
        gate: &super::SeaOrmModuleStaticDistributionRolloutService<TestNativeMaintenanceGate, ()>,
        operator: &ModuleCommandContext,
        traffic: &super::ModuleStaticNativeTrafficCommand,
        ingress: super::ModuleStaticNativeIngressClaimCommand,
        proof: super::ModuleStaticNativeIngressObservationCommand,
        receipt: super::ModuleStaticNativeIngressObservationReceipt,
        traffic_expiry: chrono::DateTime<Utc>,
        scenario: &str,
    ) -> super::ModuleStaticNativeServingLease {
        use super::*;
        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        let mut context = operator.clone();
        context.idempotency_key = Uuid::new_v4();
        let command = ModuleStaticNativeServingAuthorizationCommand {
            ingress: receipt,
            executor_id: ingress.actor_id,
            node_id: ingress.node_id.clone(),
            evidence_digest: digest('e'),
            authorized_until: Utc::now() + chrono::Duration::seconds(20),
            context,
        };
        let inspected = gate
            .inspect_native_serving_plan(&command.ingress, &command.node_id)
            .await
            .unwrap();
        assert_eq!(inspected.executor_id, ingress.actor_id);
        assert_eq!(inspected.boot, traffic.boot);
        assert_eq!(inspected.backend_port, traffic.loopback_port);
        assert!(
            gate.inspect_native_serving_plan(&command.ingress, "different-node")
                .await
                .is_err()
        );
        assert!(
            inspect_native_recovery_cutover(db, &command.ingress, &command.node_id)
                .await
                .is_err(),
            "Update ingress observation is not a Recovery cutover plan"
        );
        let mut substituted = command.ingress.clone();
        substituted.evidence_digest = digest('f');
        assert!(
            gate.inspect_native_serving_plan(&substituted, &command.node_id)
                .await
                .is_err()
        );
        let key = command.context.idempotency_key;
        db.execute_unprepared("CREATE TABLE fixture_serving_approvals (proof TEXT, actor TEXT)")
            .await
            .unwrap();
        assert!(
            verify_native_serving_lease(db, &traffic.boot, traffic.loopback_port, key)
                .await
                .is_err()
        );
        assert!(
            gate.authorize_native_serving(command.clone())
                .await
                .is_err()
        );
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO fixture_serving_approvals VALUES ({}, {})",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![
                command.evidence_digest.clone().into(),
                operator.actor_id.to_string().into(),
            ],
        ))
        .await
        .unwrap();
        assert!(
            gate.authorize_native_serving(ModuleStaticNativeServingAuthorizationCommand {
                executor_id: Uuid::new_v4(),
                ..command.clone()
            })
            .await
            .is_err()
        );
        if backend == SupportedBackend::Sqlite && scenario == "workers" {
            db.execute_unprepared("CREATE TRIGGER fixture_revoke_serving_authority AFTER INSERT ON module_static_native_serving_leases BEGIN DELETE FROM fixture_serving_approvals WHERE proof = NEW.evidence_digest; END").await.unwrap();
            assert!(matches!(
                gate.authorize_native_serving(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            db.execute_unprepared("DROP TRIGGER fixture_revoke_serving_authority")
                .await
                .unwrap();
            db.execute_unprepared("CREATE TRIGGER fixture_rewrite_serving_receipt AFTER INSERT ON module_static_native_serving_leases BEGIN UPDATE module_static_native_serving_leases SET trace_id = 'altered-receipt' WHERE rollout_id = NEW.rollout_id; END").await.unwrap();
            assert!(matches!(
                gate.authorize_native_serving(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
            ));
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_serving_receipt")
                .await
                .unwrap();
        }
        let first = gate
            .authorize_native_serving(command.clone())
            .await
            .unwrap();
        assert_eq!(
            gate.authorize_native_serving(command.clone())
                .await
                .unwrap(),
            first
        );
        let mut altered_context = command.clone();
        altered_context.context.trace_id = "different-trace".into();
        assert!(matches!(
            gate.authorize_native_serving(altered_context).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        assert!(
            confirm_native_serving_continuity(
                db,
                &ModuleStaticNativeTrafficCommand {
                    attestation_digest: digest('f'),
                    ..traffic.clone()
                },
                key
            )
            .await
            .is_err(),
            "the consumed traffic key is not a substitute for its attestation"
        );
        assert!(first.expires_at > traffic_expiry);
        assert_eq!(first.generation, 1);
        assert!(
            gate.inspect_native_activation(traffic.boot.rollout_id, first.lease_key)
                .await
                .is_err(),
            "initial serving offer is not a verified renewal"
        );
        let executor = SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
            db.clone(),
            ControlPlaneInfrastructure::default(),
        );
        let read = ModuleStaticNativeServingReadCommand {
            rollout_id: ingress.rollout_id,
            lease_key: key,
            node_id: ingress.node_id.clone(),
            executor_id: ingress.actor_id,
        };
        assert_eq!(
            executor
                .read_native_serving(read.clone())
                .await
                .unwrap()
                .expires_at,
            first.expires_at
        );
        assert!(
            executor
                .read_native_serving(ModuleStaticNativeServingReadCommand {
                    node_id: "different-node".into(),
                    ..read
                })
                .await
                .is_err()
        );
        assert!(
            verify_native_serving_lease(db, &traffic.boot, traffic.loopback_port + 1, key)
                .await
                .is_err()
        );

        assert!(
            confirm_native_serving_continuity(
                db,
                &ModuleStaticNativeTrafficCommand {
                    decision_key: Uuid::new_v4(),
                    ..traffic.clone()
                },
                key
            )
            .await
            .is_err()
        );
        if backend == SupportedBackend::Sqlite && scenario == "workers-active" {
            db.execute_unprepared("CREATE TRIGGER fixture_rewrite_continuity AFTER UPDATE OF activation_continuity ON module_static_native_serving_leases BEGIN UPDATE module_static_native_serving_leases SET activation_continuity = FALSE WHERE rollout_id = NEW.rollout_id; END").await.unwrap();
            assert!(
                confirm_native_serving_continuity(db, traffic, key)
                    .await
                    .is_err()
            );
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_continuity")
                .await
                .unwrap();
        }
        if scenario.starts_with("workers-active") {
            confirm_native_serving_continuity(db, traffic, key)
                .await
                .unwrap();
        }
        let mut renew = ModuleStaticNativeServingRenewCommand {
            lease_key: key,
            expected_generation: first.generation,
            observation: proof.observation,
            node_id: ingress.node_id.clone(),
            executor_id: ingress.actor_id,
        };
        assert!(
            executor.renew_native_serving(renew.clone()).await.is_err(),
            "initial probe is not renewal evidence"
        );
        // Renew while the first serving lease is still current. Waiting until
        // the five-second traffic gate expires without a renewal leaves only
        // the incidental latency between two five-second lease issuances.
        // A legitimate newer probe gives the post-bridge checks their own
        // real renewal window without weakening production lease deadlines.
        let renewal_at = first.issued_at + chrono::Duration::seconds(2);
        let delay = (renewal_at - Utc::now()).to_std().unwrap_or_default();
        tokio::time::sleep(delay).await;
        let tx = db.begin().await.unwrap();
        renew.observation.checked_at = rollout_lease_database_now(&tx).await.unwrap();
        tx.commit().await.unwrap();
        let bridge_renewal = executor.renew_native_serving(renew.clone()).await.unwrap();
        assert_eq!(bridge_renewal.generation, 2);
        assert!(bridge_renewal.expires_at > traffic_expiry);
        renew.expected_generation = bridge_renewal.generation;
        // A separate serving lease can span expiry of the temporary bridges;
        // their old keys still cannot be used to publish or reactivate.
        let delay = (traffic_expiry - Utc::now()).to_std().unwrap_or_default();
        tokio::time::sleep(delay + std::time::Duration::from_millis(50)).await;
        assert!(
            executor
                .claim_native_ingress(ingress)
                .await
                .unwrap()
                .is_none()
        );
        assert!(revalidate_native_traffic(db, traffic).await.is_err());
        let tx = db.begin().await.unwrap();
        renew.observation.checked_at = rollout_lease_database_now(&tx).await.unwrap();
        tx.commit().await.unwrap();
        assert!(
            executor
                .renew_native_serving(ModuleStaticNativeServingRenewCommand {
                    executor_id: Uuid::new_v4(),
                    ..renew.clone()
                })
                .await
                .is_err()
        );
        assert!(
            executor
                .renew_native_serving(ModuleStaticNativeServingRenewCommand {
                    observation: ModuleStaticNativeIngressObservation {
                        process_id: traffic.boot.process_id + 1,
                        ..renew.observation.clone()
                    },
                    ..renew.clone()
                })
                .await
                .is_err()
        );
        if backend == SupportedBackend::Sqlite && scenario == "workers" {
            db.execute_unprepared(&format!("CREATE TRIGGER fixture_rewrite_serving_renew AFTER UPDATE OF generation ON module_static_native_serving_leases BEGIN UPDATE module_static_native_serving_leases SET last_observation_digest = '{}' WHERE rollout_id = NEW.rollout_id; END", digest('f'))).await.unwrap();
            assert!(executor.renew_native_serving(renew.clone()).await.is_err());
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_serving_renew")
                .await
                .unwrap();
        }
        let next = executor.renew_native_serving(renew.clone()).await.unwrap();
        assert_eq!(next.generation, 3);
        assert!(
            confirm_native_serving_continuity(db, traffic, key)
                .await
                .is_err(),
            "continuity must be confirmed at the original handoff"
        );
        if !scenario.starts_with("workers-active") {
            assert!(
                gate.inspect_native_activation(traffic.boot.rollout_id, key)
                    .await
                    .is_err(),
                "a legacy successor can renew but cannot activate"
            );
        }
        assert!(next.expires_at > bridge_renewal.expires_at);
        assert!(
            executor.renew_native_serving(renew.clone()).await.is_err(),
            "old generation cannot renew"
        );
        renew.expected_generation = next.generation;
        assert!(
            executor.renew_native_serving(renew.clone()).await.is_err(),
            "same sample cannot renew under a new generation"
        );
        assert_eq!(
            verify_native_serving_lease(db, &traffic.boot, traffic.loopback_port, key)
                .await
                .unwrap()
                .expires_at,
            next.expires_at
        );
        if scenario == "workers-serving-expired" {
            let delay = (next.expires_at - Utc::now()).to_std().unwrap_or_default();
            tokio::time::sleep(delay + std::time::Duration::from_millis(50)).await;
            let tx = db.begin().await.unwrap();
            renew.observation.checked_at = rollout_lease_database_now(&tx).await.unwrap();
            tx.commit().await.unwrap();
            assert!(
                executor.renew_native_serving(renew).await.is_err(),
                "expired lease cannot be revived"
            );
            assert!(
                verify_native_serving_lease(db, &traffic.boot, traffic.loopback_port, key)
                    .await
                    .is_err()
            );
        }
        next
    }

    async fn verify_recovery_preparation_keeps_serving(
        db: &sea_orm::DatabaseConnection,
        operator: &ModuleCommandContext,
        serving: &super::ModuleStaticNativeServingLease,
        mut observation: super::ModuleStaticNativeIngressObservation,
        activate_recovery: bool,
    ) {
        use super::*;

        let state = load_rollout_state(db, false).await.unwrap();
        let release = load_release_state(db, false).await.unwrap();
        let incumbent = load_rollout(db, serving.bridge.boot.rollout_id, false)
            .await
            .unwrap();
        let retained = load_rollout(db, incumbent.predecessor_rollout_id.unwrap(), false)
            .await
            .unwrap();
        let events = CapturingEventWriter::default();
        let owner = SeaOrmModuleStaticDistributionRolloutService {
            db: db.clone(),
            authorizer: TestNativeMaintenanceGate,
            topology: FixedStageTopology(ModuleStaticDistributionTopologySnapshot {
                topology_reference: retained.topology_reference.clone(),
                topology_digest: retained.topology_digest.clone(),
                assignments: retained
                    .assignments
                    .iter()
                    .map(|assignment| ModuleStaticDistributionAssignment {
                        node_id: assignment.node_id.clone(),
                        role: assignment.role,
                        candidate_artifact_digest: assignment.candidate_artifact_digest.clone(),
                    })
                    .collect(),
            }),
            infrastructure: ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(events.clone())),
        };
        let mut request = ModuleStaticDistributionRecoveryRequest {
            current_rollout_id: incumbent.rollout_id,
            expected_release_state_revision: release.revision,
            expected_rollout_state_revision: state.revision,
            policy_revision: incumbent.policy_revision.clone(),
            reason: "native serving continuity fixture".into(),
            context: operator.clone(),
        };
        request.context.idempotency_key = Uuid::new_v4();
        assert!(matches!(
            owner
                .recover(ModuleStaticDistributionRecoveryRequest {
                    expected_rollout_state_revision: state.revision - 1,
                    ..request.clone()
                })
                .await,
            Err(ModuleStaticDistributionRolloutError::StaleRollout)
        ));
        assert_eq!(load_rollout_state(db, false).await.unwrap(), state);
        let recovery = owner.recover(request.clone()).await.unwrap();
        assert!(recovery.created);
        assert_eq!(
            owner.recover(request).await.unwrap().rollout_id,
            recovery.rollout_id
        );
        assert_eq!(events.0.lock().unwrap().len(), 1);
        let staged = load_rollout(db, recovery.rollout_id, false).await.unwrap();
        assert_eq!(
            staged.status,
            ModuleStaticDistributionRolloutStatus::Preparing
        );
        assert_eq!(
            staged.distribution_release_id,
            retained.distribution_release_id
        );
        assert_eq!(
            staged.assignments[0].candidate_artifact_digest,
            retained.assignments[0].candidate_artifact_digest
        );
        assert_eq!(
            load_rollout_state(db, false).await.unwrap(),
            ModuleDesiredObservedState {
                revision: recovery.rollout_state_revision,
                desired_id: Some(recovery.rollout_id),
                observed_id: Some(incumbent.rollout_id)
            }
        );
        assert_eq!(load_release_state(db, false).await.unwrap(), release);
        assert_eq!(
            load_rollout(db, incumbent.rollout_id, false).await.unwrap(),
            incumbent
        );
        assert!(
            owner
                .inspect_native_drain_plan(recovery.rollout_id, &serving.bridge.boot.node_id)
                .await
                .is_err(),
            "recovery staging must not grant native drain"
        );
        assert!(
            owner
                .inspect_native_launch_plan(recovery.rollout_id, &serving.bridge.boot.node_id)
                .await
                .is_err(),
            "recovery staging must not grant native launch"
        );
        assert_eq!(
            verify_native_serving_lease(
                db,
                &serving.bridge.boot,
                serving.bridge.backend_port,
                serving.lease_key
            )
            .await
            .unwrap()
            .expires_at,
            serving.expires_at
        );
        let snapshot = db.begin().await.unwrap();
        assert!(
            super::native_activation::has_current_activation_or_legacy_observation(
                &snapshot,
                &incumbent,
                load_rollout_state(&snapshot, false).await.unwrap(),
                load_release_state(&snapshot, false).await.unwrap(),
            )
            .await
            .unwrap()
        );
        snapshot.rollback().await.unwrap();

        let tx = db.begin().await.unwrap();
        let executor_id =
            super::native_serving::load_serving_lease(&tx, incumbent.rollout_id, serving.lease_key)
                .await
                .unwrap()
                .unwrap()
                .executor_id;
        observation.checked_at = rollout_lease_database_now(&tx).await.unwrap();
        tx.rollback().await.unwrap();
        let executor = SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
            db.clone(),
            ControlPlaneInfrastructure::default(),
        );
        let renewed = executor
            .renew_native_serving(ModuleStaticNativeServingRenewCommand {
                lease_key: serving.lease_key,
                expected_generation: serving.generation,
                observation,
                node_id: serving.bridge.boot.node_id.clone(),
                executor_id,
            })
            .await
            .unwrap();
        assert_eq!(renewed.generation, serving.generation + 1);
        assert_eq!(renewed.lease_key, serving.lease_key);
        assert_eq!(renewed.bridge, serving.bridge);
        assert!(renewed.expires_at > serving.expires_at);

        let node = &serving.bridge.boot.node_id;
        assert!(
            owner
                .inspect_native_recovery_drain_plan(recovery.rollout_id, node)
                .await
                .is_err(),
            "a pending Recovery has no stop plan"
        );
        let preparation = SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
            db.clone(),
            ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(CapturingEventWriter::default())),
        );
        let claim = preparation
            .claim_preparation(ModuleStaticDistributionAssignmentClaimCommand {
                node_id: node.clone(),
                agent_id: "recovery-preparer".into(),
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(claim.rollout.rollout_id, recovery.rollout_id);
        assert_eq!(claim.assignment.phase, ModuleReconciliationPhase::Pending);
        let report = ModuleStaticDistributionAssignmentReport {
            claim_id: claim.claim_id,
            rollout_id: claim.rollout.rollout_id,
            node_id: claim.assignment.node_id.clone(),
            role: claim.assignment.role,
            candidate_artifact_digest: claim.assignment.candidate_artifact_digest.clone(),
            expected_observation_revision: claim.expected_observation_revision,
            phase: ModuleReconciliationPhase::Prepared,
            distribution_release_id: claim.rollout.distribution_release_id,
            distribution_release_revision: claim.rollout.distribution_release_revision,
            composition_revision: claim.rollout.composition_revision,
            composition_digest: claim.rollout.composition_digest.clone(),
            bundle_root_digest: claim.rollout.bundle_root_digest.clone(),
            role_set_digest: claim.rollout.role_set_digest.clone(),
            policy_revision: claim.rollout.policy_revision.clone(),
            executor_mode: claim.rollout.executor_mode,
            health_evidence: None,
            failure: None,
            agent_id: "recovery-preparer".into(),
            idempotency_key: Uuid::new_v4(),
        };
        assert_eq!(
            preparation.report_assignment(report).await.unwrap().phase,
            ModuleReconciliationPhase::Prepared
        );
        let plan = owner
            .inspect_native_recovery_drain_plan(recovery.rollout_id, node)
            .await
            .unwrap();
        assert_eq!(plan.predecessor_pid, Some(serving.bridge.boot.process_id));
        assert_eq!(
            plan.candidate.distribution_release_id,
            retained.distribution_release_id
        );
        assert_eq!(plan.predecessor.rollout_id, incumbent.rollout_id);
        assert!(
            owner
                .inspect_native_recovery_drain_plan(recovery.rollout_id, "other-node")
                .await
                .is_err()
        );

        let dispatch = ModuleStaticNativeDrainClaimCommand {
            predecessor_rollout_id: incumbent.rollout_id,
            node_id: node.clone(),
            actor_id: executor_id,
            dispatch_key: Uuid::new_v4(),
        };
        assert!(
            executor
                .claim_native_recovery_drain(dispatch.clone())
                .await
                .unwrap()
                .is_none(),
            "a prepared Recovery without a signed decision must not dispatch"
        );

        let mut approval = ModuleStaticNativeDrainAuthorizationCommand {
            rollout_id: recovery.rollout_id,
            node_id: node.clone(),
            expected_plan_digest: plan.plan_digest.clone(),
            maintenance_evidence_digest: digest('a'),
            expires_at: Utc::now() + chrono::Duration::seconds(10),
            context: operator.clone(),
        };
        approval.context.idempotency_key = Uuid::new_v4();
        db.execute_unprepared(
            "CREATE TABLE fixture_recovery_stop_approvals (plan TEXT, evidence TEXT, actor TEXT)",
        )
        .await
        .unwrap();
        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        let decision = |table| {
            Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO {table} VALUES ({}, {}, {})",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3)
                ),
                vec![
                    plan.plan_digest.clone().into(),
                    approval.maintenance_evidence_digest.clone().into(),
                    operator.actor_id.to_string().into(),
                ],
            )
        };
        db.execute_raw(decision("fixture_maintenance_approvals"))
            .await
            .unwrap();
        assert!(matches!(
            owner
                .authorize_native_recovery_drain(approval.clone())
                .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        assert!(
            owner
                .authorize_native_drain(approval.clone())
                .await
                .is_err(),
            "an Update decision must not enter the Recovery path"
        );
        db.execute_raw(decision("fixture_recovery_stop_approvals"))
            .await
            .unwrap();
        assert!(matches!(
            owner
                .authorize_native_recovery_drain(ModuleStaticNativeDrainAuthorizationCommand {
                    expires_at: Utc::now() - chrono::Duration::seconds(1),
                    ..approval.clone()
                })
                .await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        assert_eq!(
            owner
                .authorize_native_recovery_drain(approval.clone())
                .await
                .unwrap()
                .plan_digest,
            plan.plan_digest
        );
        assert_eq!(
            owner
                .authorize_native_recovery_drain(approval.clone())
                .await
                .unwrap()
                .plan_digest,
            plan.plan_digest
        );
        let mut duplicate = approval;
        duplicate.context.idempotency_key = Uuid::new_v4();
        assert!(matches!(
            owner.authorize_native_recovery_drain(duplicate).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));

        assert!(
            executor
                .claim_native_drain(ModuleStaticNativeDrainClaimCommand {
                    predecessor_rollout_id: incumbent.rollout_id,
                    node_id: node.clone(),
                    actor_id: executor_id,
                    dispatch_key: Uuid::new_v4(),
                })
                .await
                .unwrap()
                .is_none(),
            "legacy Update drain cannot dispatch a Recovery grant"
        );
        for invalid in [
            ModuleStaticNativeDrainClaimCommand {
                actor_id: Uuid::new_v4(),
                ..dispatch.clone()
            },
            ModuleStaticNativeDrainClaimCommand {
                node_id: "another-node".into(),
                ..dispatch.clone()
            },
            ModuleStaticNativeDrainClaimCommand {
                predecessor_rollout_id: retained.rollout_id,
                ..dispatch.clone()
            },
        ] {
            assert!(
                executor
                    .claim_native_recovery_drain(invalid)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        let work = executor
            .claim_native_recovery_drain(dispatch.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(work.predecessor_pid, serving.bridge.boot.process_id);
        assert_eq!(work.work.candidate.rollout_id, recovery.rollout_id);
        assert_eq!(work.work.predecessor.rollout_id, incumbent.rollout_id);
        assert_eq!(work.work.dispatch_key, dispatch.dispatch_key);
        assert!(work.work.remaining_window().is_some());
        assert!(work.work.expires_at <= renewed.expires_at);
        assert!(
            work.work.predecessor.assignments[0]
                .active_claim_id
                .is_none()
        );
        assert!(
            work.work.predecessor.assignments[0]
                .health_evidence
                .is_none()
        );
        let replay = executor
            .claim_native_recovery_drain(dispatch.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(replay.work.expires_at, work.work.expires_at);
        let second = ModuleStaticNativeDrainClaimCommand {
            dispatch_key: Uuid::new_v4(),
            ..dispatch.clone()
        };
        assert!(
            executor
                .claim_native_recovery_drain(second.clone())
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            owner
                .inspect_native_launch_plan(recovery.rollout_id, node)
                .await
                .is_err()
        );
        assert_eq!(load_release_state(db, false).await.unwrap(), release);
        assert_eq!(
            verify_native_serving_lease(
                db,
                &serving.bridge.boot,
                serving.bridge.backend_port,
                serving.lease_key
            )
            .await
            .unwrap()
            .generation,
            renewed.generation
        );
        db.execute_unprepared("UPDATE module_static_native_drain_authorizations SET dispatch_expires_at = '2000-01-01T00:00:00Z' WHERE dispatch_key IS NOT NULL")
            .await.unwrap();
        assert!(
            executor
                .claim_native_recovery_drain(dispatch)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            executor
                .claim_native_recovery_drain(second)
                .await
                .unwrap()
                .is_none(),
            "an expired Recovery dispatch cannot be re-issued"
        );

        let exit = ModuleStaticNativeRecoveryExit {
            incumbent: serving.bridge.boot.clone(),
            recovery_rollout_id: recovery.rollout_id,
            recovery_dispatch_key: work.work.dispatch_key,
            retained_artifact_digest: work.work.candidate.assignments[0]
                .candidate_artifact_digest
                .clone(),
            rollout_state_revision: work.work.rollout_state_revision,
            candidate_observation_revision: work.work.candidate.assignments[0].observation_revision,
            predecessor_observation_revision: work.work.predecessor.assignments[0]
                .observation_revision,
            trace_id: work.work.trace_id.clone(),
            correlation_id: work.work.correlation_id,
        };
        assert!(
            executor
                .record_attested_native_recovery_drain(exit.clone(), node.clone(), Uuid::new_v4())
                .await
                .is_err()
        );
        let mut wrong_pid = exit.clone();
        wrong_pid.incumbent.process_id += 1;
        assert!(
            executor
                .record_attested_native_recovery_drain(wrong_pid, node.clone(), executor_id)
                .await
                .is_err()
        );
        let mut wrong_dispatch = exit.clone();
        wrong_dispatch.recovery_dispatch_key = Uuid::new_v4();
        assert!(
            executor
                .record_attested_native_recovery_drain(wrong_dispatch, node.clone(), executor_id)
                .await
                .is_err()
        );
        assert!(
            owner
                .inspect_native_recovery_launch_plan(recovery.rollout_id, node)
                .await
                .is_err(),
            "a dispatch without a durable exit is not a launch plan"
        );
        let receipt = executor
            .record_attested_native_recovery_drain(exit.clone(), node.clone(), executor_id)
            .await
            .unwrap();
        assert_eq!(
            receipt,
            executor
                .record_attested_native_recovery_drain(exit.clone(), node.clone(), executor_id)
                .await
                .unwrap()
        );
        assert!(
            executor
                .record_attested_native_recovery_drain(exit, node.clone(), Uuid::new_v4())
                .await
                .is_err()
        );
        let plan = owner
            .inspect_native_recovery_launch_plan(recovery.rollout_id, node)
            .await
            .unwrap();
        assert_eq!(plan.drain_receipt, receipt);
        assert_eq!(
            plan.candidate_artifact_digest,
            retained.assignments[0].candidate_artifact_digest
        );
        assert!(
            owner
                .authorize_native_recovery_launch(ModuleStaticNativeLaunchAuthorizationCommand {
                    rollout_id: recovery.rollout_id,
                    node_id: node.clone(),
                    expected_launch_plan_digest: plan.launch_plan_digest.clone(),
                    signed_evidence_digest: digest('b'),
                    expires_at: Utc::now() + chrono::Duration::seconds(20),
                    context: operator.clone(),
                })
                .await
                .is_err(),
            "the existing Update authorizer must not authorize Recovery launch"
        );

        assert!(
            verify_native_serving_lease(
                db,
                &serving.bridge.boot,
                serving.bridge.backend_port,
                serving.lease_key
            )
            .await
            .is_err()
        );
        assert_eq!(load_release_state(db, false).await.unwrap(), release);
        assert_eq!(
            load_rollout_state(db, false).await.unwrap().observed_id,
            Some(incumbent.rollout_id)
        );
        assert!(
            owner
                .inspect_native_launch_plan(recovery.rollout_id, node)
                .await
                .is_err()
        );
        if activate_recovery {
            Box::pin(recovery_serving::verify_recovery_serving_lease(
                db,
                operator,
                &plan,
                recovery.rollout_id,
                node,
                executor_id,
            ))
            .await;
        }
    }

    async fn verify_activation_cutover(
        db: &sea_orm::DatabaseConnection,
        gate: &super::SeaOrmModuleStaticDistributionRolloutService<TestNativeMaintenanceGate, ()>,
        operator: &ModuleCommandContext,
        renewed: &super::ModuleStaticNativeServingLease,
    ) {
        use super::*;
        let rollout_id = renewed.bridge.boot.rollout_id;
        let plan = gate
            .inspect_native_activation(rollout_id, renewed.lease_key)
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "activation inspect failed after generation {} ({:?} readiness): {error}",
                    renewed.generation, renewed.bridge.approved_readiness_status,
                )
            });
        assert_eq!(plan.lease.generation, renewed.generation);
        let before = load_rollout_state(db, false).await.unwrap();
        let release_before = load_release_state(db, false).await.unwrap();
        assert_eq!(before.desired_id, Some(rollout_id));
        assert_ne!(before.observed_id, Some(rollout_id));
        let mut command = ModuleStaticNativeActivationCommand {
            rollout_id,
            lease_key: renewed.lease_key,
            expected_generation: renewed.generation,
            node_id: renewed.bridge.boot.node_id.clone(),
            artifact_digest: renewed.bridge.boot.artifact_digest.clone(),
            expires_at: renewed.expires_at,
            expected_observation_digest: plan.observation_digest,
            allow_degraded: false,
            context: operator.clone(),
        };
        command.context.idempotency_key = Uuid::new_v4();
        db.execute_unprepared("CREATE TABLE fixture_activation_approvals (proof TEXT, actor TEXT)")
            .await
            .unwrap();
        assert!(matches!(
            gate.activate_native_serving(command.clone()).await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));

        let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO fixture_activation_approvals VALUES ({}, {})",
                backend.placeholder(1),
                backend.placeholder(2)
            ),
            vec![
                command.expected_observation_digest.clone().into(),
                operator.actor_id.to_string().into(),
            ],
        ))
        .await
        .unwrap();
        if renewed.bridge.approved_readiness_status == ModuleStaticNativeReadinessStatus::Degraded {
            // Serving tolerated degraded health, but activation does not
            // inherit that choice: an independent operator must allow it.
            assert!(matches!(
                gate.activate_native_serving(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            command.allow_degraded = true;
        }
        // This adapter deliberately cannot append an outbox event. All
        // release, observation and continuity writes must roll back together.
        assert!(matches!(
            gate.activate_native_serving(command.clone()).await,
            Err(ModuleStaticDistributionRolloutError::Store(_))
        ));
        assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
        assert_eq!(load_release_state(db, false).await.unwrap(), release_before);
        assert_eq!(
            load_rollout(db, rollout_id, false).await.unwrap().status,
            ModuleStaticDistributionRolloutStatus::Preparing
        );
        assert_eq!(
            verify_native_serving_lease(
                db,
                &renewed.bridge.boot,
                renewed.bridge.backend_port,
                renewed.lease_key
            )
            .await
            .unwrap()
            .expires_at,
            renewed.expires_at
        );

        let events = CapturingEventWriter::default();
        let writer = SeaOrmModuleStaticDistributionRolloutService {
            db: db.clone(),
            authorizer: TestNativeMaintenanceGate,
            topology: (),
            infrastructure: ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(events.clone())),
        };
        assert!(matches!(
            writer
                .activate_native_serving(ModuleStaticNativeActivationCommand {
                    expected_generation: command.expected_generation + 1,
                    ..command.clone()
                })
                .await,
            Err(ModuleStaticDistributionRolloutError::StaleRollout)
        ));
        assert!(matches!(
            writer
                .activate_native_serving(ModuleStaticNativeActivationCommand {
                    artifact_digest: format!("sha256:{}", "0".repeat(64)),
                    ..command.clone()
                })
                .await,
            Err(ModuleStaticDistributionRolloutError::StaleRollout)
        ));
        if backend == SupportedBackend::Sqlite {
            db.execute_unprepared("CREATE TRIGGER fixture_revoke_activation_authority AFTER INSERT ON module_static_native_serving_activations BEGIN DELETE FROM fixture_activation_approvals; END").await.unwrap();
            assert!(matches!(
                writer.activate_native_serving(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
            assert_eq!(load_release_state(db, false).await.unwrap(), release_before);
            db.execute_unprepared("DROP TRIGGER fixture_revoke_activation_authority")
                .await
                .unwrap();
            // The non-durable test writer captures calls even for a rolled-back transaction.
            events.0.lock().unwrap().clear();
            db.execute_unprepared("CREATE TRIGGER fixture_rewrite_activation_receipt AFTER INSERT ON module_static_native_serving_activations BEGIN UPDATE module_static_native_serving_activations SET observation_revision = NEW.observation_revision + 1 WHERE rollout_id = NEW.rollout_id; END").await.unwrap();
            assert!(
                writer
                    .activate_native_serving(command.clone())
                    .await
                    .is_err()
            );
            assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
            assert_eq!(load_release_state(db, false).await.unwrap(), release_before);
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_activation_receipt")
                .await
                .unwrap();
            events.0.lock().unwrap().clear();
            db.execute_unprepared(&format!("CREATE TRIGGER fixture_rewrite_activation_facts AFTER UPDATE OF phase ON module_static_distribution_rollout_assignments WHEN NEW.phase = 'active' BEGIN UPDATE module_static_distribution_rollout_assignments SET observed_composition_digest = '{}' WHERE rollout_id = NEW.rollout_id; END", digest('f'))).await.unwrap();
            assert!(
                writer
                    .activate_native_serving(command.clone())
                    .await
                    .is_err()
            );
            assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
            assert_eq!(load_release_state(db, false).await.unwrap(), release_before);
            db.execute_unprepared("DROP TRIGGER fixture_rewrite_activation_facts")
                .await
                .unwrap();
        }
        let receipt = writer
            .activate_native_serving(command.clone())
            .await
            .unwrap();
        assert!(receipt.created);
        assert_eq!(receipt.activation_generation, renewed.generation);
        let mut altered_context = command.clone();
        altered_context.context.correlation_id = Uuid::new_v4();
        assert!(matches!(
            writer.activate_native_serving(altered_context).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        let replay = writer.activate_native_serving(command).await.unwrap();
        assert_eq!(
            replay,
            ModuleStaticNativeActivationReceipt {
                created: false,
                ..receipt
            }
        );
        assert_eq!(
            events.0.lock().unwrap().len(),
            3,
            "activation is not re-announced"
        );
        let heads = load_rollout_state(db, false).await.unwrap();
        assert_eq!(heads.converged_id(), Some(rollout_id));
        let rollout = load_rollout(db, rollout_id, false).await.unwrap();
        assert_eq!(
            rollout.status,
            ModuleStaticDistributionRolloutStatus::Converged
        );
        assert_eq!(
            rollout.assignments[0].phase,
            ModuleReconciliationPhase::Active
        );
        assert_eq!(rollout.assignments[0].active_claim_id, None);
        assert_eq!(
            load_release_state(db, false)
                .await
                .unwrap()
                .active_release_id,
            Some(rollout.distribution_release_id)
        );
        assert_eq!(
            verify_native_serving_lease(
                db,
                &renewed.bridge.boot,
                renewed.bridge.backend_port,
                renewed.lease_key
            )
            .await
            .unwrap()
            .expires_at,
            renewed.expires_at,
            "activation must not extend or revoke the current lease"
        );
    }

    // Resolve once for all native children in this fixture. A compatible
    // rehearsal uses the Content distribution by default; the specialized
    // incompatible Channel journal scenario retains its Digital Case input.
    fn native_stock_manifest(
        explicit: Option<std::path::PathBuf>,
        version_migration: bool,
    ) -> std::path::PathBuf {
        let path = explicit.unwrap_or_else(|| {
            let name = if version_migration {
                "modules.digital-case.toml"
            } else {
                "modules.content.toml"
            };
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../..")
                .join(name)
        });
        std::fs::canonicalize(path).expect("native stock composition manifest")
    }

    #[test]
    fn native_stock_manifest_defaults_to_content_for_compatible_rehearsal() {
        let content = native_stock_manifest(None, false);
        let digital_case = native_stock_manifest(None, true);
        assert_eq!(content.file_name().unwrap(), "modules.content.toml");
        assert_eq!(
            digital_case.file_name().unwrap(),
            "modules.digital-case.toml"
        );
        assert_ne!(content, digital_case);
        assert_eq!(
            native_stock_manifest(Some(digital_case.clone()), false),
            digital_case
        );
        assert_eq!(native_stock_manifest(Some(content.clone()), true), content);
        let manifest: toml::Value =
            toml::from_str(&std::fs::read_to_string(content).unwrap()).unwrap();
        let modules = manifest["modules"].as_table().unwrap();
        for slug in ["auth", "modules", "channel", "content", "blog", "forum"] {
            assert!(
                modules.contains_key(slug),
                "Content composition lacks {slug}"
            );
        }
        for slug in ["product", "digital_key", "marketplace"] {
            assert!(
                !modules.contains_key(slug),
                "Content composition unexpectedly includes {slug}"
            );
        }
    }

    struct SuccessorBootFixture {
        database: rustok_test_utils::postgres_fixture::PostgresDatabase,
        update_rehearsal: Option<rustok_test_utils::postgres_fixture::PostgresDatabase>,
        recovery_rehearsal: Option<rustok_test_utils::postgres_fixture::PostgresDatabase>,
        manifest: std::path::PathBuf,
        binary: std::path::PathBuf,
        endpoint: url::Url,
        artifact_digest: String,
        config: tempfile::TempDir,
        port: u16,
    }

    struct SignedSuccessorBootFixture {
        _scratch: tempfile::TempDir,
        layout: rustok_runtime::InstanceLayout,
        evidence_path: std::path::PathBuf,
        evidence_digest: String,
        public_key: String,
        operations_release_id: Uuid,
    }

    impl SuccessorBootFixture {
        fn new(
            binary: std::path::PathBuf,
            database: rustok_test_utils::postgres_fixture::PostgresDatabase,
            update_rehearsal: Option<rustok_test_utils::postgres_fixture::PostgresDatabase>,
            recovery_rehearsal: Option<rustok_test_utils::postgres_fixture::PostgresDatabase>,
        ) -> Self {
            let endpoint = url::Url::parse(database.url()).unwrap();
            let manifest = native_stock_manifest(
                std::env::var_os("RUSTOK_NATIVE_SUCCESSOR_TEST_MODULES_MANIFEST")
                    .map(std::path::PathBuf::from),
                stock_activation::with_version_migration(),
            );
            use sha2::{Digest, Sha256};
            use std::io::Read;
            let binary = std::fs::canonicalize(binary).unwrap();
            let mut file = std::fs::File::open(&binary).unwrap();
            let mut hash = Sha256::new();
            let mut buffer = [0; 64 * 1024];
            loop {
                let n = file.read(&mut buffer).unwrap();
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
            }
            Self {
                database,
                update_rehearsal,
                recovery_rehearsal,
                manifest,
                binary,
                endpoint,
                artifact_digest: format!("sha256:{}", hex::encode(hash.finalize())),
                config: tempfile::tempdir().unwrap(),
                port: std::net::TcpListener::bind("127.0.0.1:0")
                    .unwrap()
                    .local_addr()
                    .unwrap()
                    .port(),
            }
        }

        fn runtime_command(&self) -> tokio::process::Command {
            self.runtime_command_for(&self.binary)
        }

        fn runtime_command_for(&self, binary: &std::path::Path) -> tokio::process::Command {
            let mut command = tokio::process::Command::new(binary);
            command
                .env_clear()
                .current_dir(self.config.path())
                .env("RUSTOK_INSTANCE_ROOT", self.config.path())
                .env("RUSTOK_ENV", "browser-smoke")
                .env("RUSTOK_CONFIG_DIR", self.config.path())
                .env("RUSTOK_MODULES_MANIFEST", &self.manifest)
                .env(
                    "RUSTOK_JWT_KEYRING_FILE",
                    self.config.path().join("jwt.json"),
                )
                .env("RUSTOK_BINDING", "127.0.0.1")
                .env("RUSTOK_PORT", self.port.to_string())
                .env("DATABASE_URL", self.endpoint.as_str())
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            command
        }

        async fn prepare_existing_runtime(&self) {
            assert!(self.endpoint.path().starts_with("/native_boot_test_"));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(
                    self.config.path(),
                    std::fs::Permissions::from_mode(0o700),
                )
                .unwrap();
            }
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
            std::fs::copy(
                root.join("apps/server/config/browser-smoke.yaml"),
                self.config.path().join("browser-smoke.yaml"),
            )
            .unwrap();
            if stock_activation::predecessor_binary().is_some() {
                let path = self.config.path().join("browser-smoke.yaml");
                let config = std::fs::read_to_string(&path).unwrap();
                assert!(config.contains("registration_enabled: false"));
                std::fs::write(
                    &path,
                    config.replace("registration_enabled: false", "registration_enabled: true"),
                )
                .unwrap();
            }
            let baseline = if stock_activation::with_version_migration() {
                stock_activation::predecessor_binary()
                    .expect("version migration needs an older binary")
            } else {
                self.binary.clone()
            };
            let mut keyring = tokio::process::Command::new("python3");
            keyring
                .arg(root.join("scripts/dev/provision-jwt-keyring.py"))
                .arg("--output")
                .arg(self.config.path().join("jwt.json"))
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            let keyring = self.database.spawn_child(&mut keyring).unwrap();
            let output = tokio::time::timeout(
                std::time::Duration::from_secs(30),
                keyring.wait_with_output_bounded(1024 * 1024),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(
                output.status.success(),
                "fixture keyring: {}",
                String::from_utf8_lossy(&output.stderr)
            );

            // Set up the disposable predecessor database through the ordinary
            // host/migration path, not a special successor startup flag.
            let baseline_log =
                std::fs::File::create(self.config.path().join("baseline.log")).unwrap();
            let mut command = self.runtime_command_for(&baseline);
            command
                .arg("native-managed")
                .env("DATABASE_AUTO_MIGRATE", "true")
                .stdout(std::process::Stdio::from(baseline_log));
            let child = self.database.spawn_child(&mut command).unwrap();
            self.wait_for_application_ready(&child).await;
            drop(child.take_stdin().await.unwrap());
            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(15),
                child.wait_with_output_bounded(4 * 1024 * 1024),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(
                outcome.status.success(),
                "fixture baseline shutdown: {}",
                String::from_utf8_lossy(&outcome.stderr)
            );
        }

        async fn wait_for_application_ready(
            &self,
            child: &rustok_test_utils::postgres_fixture::PostgresChild,
        ) {
            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(3))
                .build()
                .unwrap();
            let mut last = String::from("not listening");
            let until = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
            loop {
                if let Some(status) = child.try_wait().await.unwrap() {
                    let output = tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        child.wait_with_output_bounded(4 * 1024 * 1024),
                    )
                    .await
                    .unwrap()
                    .unwrap();
                    panic!(
                        "managed fixture exited {status} before readiness: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                }
                if let Ok(reply) = client
                    .get(format!("http://127.0.0.1:{}/health/ready", self.port))
                    .send()
                    .await
                {
                    let status = reply.status();
                    last = format!("{status}: {}", reply.text().await.unwrap());
                    if status == reqwest::StatusCode::OK {
                        return;
                    }
                }
                assert!(tokio::time::Instant::now() < until, "readiness: {last}");
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
        }

        async fn prepare_signed_document(
            &self,
            db: &sea_orm::DatabaseConnection,
            plan: &super::ModuleStaticNativeLaunchPlan,
            operator: &ModuleCommandContext,
        ) -> SignedSuccessorBootFixture {
            use base64::{Engine, engine::general_purpose::STANDARD};
            use ed25519_dalek::{Signer, SigningKey};
            use sha2::{Digest, Sha256};

            let scratch = tempfile::tempdir().unwrap();
            let placement = rustok_runtime::InstancePlacement::new(
                scratch.path().join("instance").display().to_string(),
            );
            let layout =
                rustok_runtime::InstanceLayout::resolve(placement, scratch.path()).unwrap();
            rustok_runtime::prepare_instance_layout(&layout).unwrap();
            let row = db
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT c.system_identifier::text, d.oid::bigint AS database_oid,
                     d.datname::text AS database_name,
                     pg_catalog.host(pg_catalog.inet_server_addr()) AS server_address,
                     pg_catalog.inet_server_port() AS server_port
                 FROM pg_catalog.pg_control_system() AS c
                 JOIN pg_catalog.pg_database AS d ON d.datname = pg_catalog.current_database()",
                ))
                .await
                .unwrap()
                .unwrap();
            let signer = SigningKey::from_bytes(&[71; 32]);
            let public_key = signer.verifying_key();
            let operations_release_id = Uuid::new_v4();
            let now = Utc::now();
            let (schema_digest, backup_digest) =
                if self.config.path().join("predecessor.dump").is_file() {
                    (
                        stock_activation::file_digest(
                            &self.config.path().join("release-migration.json"),
                        ),
                        stock_activation::file_digest(&self.config.path().join("predecessor.dump")),
                    )
                } else {
                    (
                        format!(
                            "sha256:{}",
                            hex::encode(Sha256::digest(stock_activation::SCHEMA_EVIDENCE))
                        ),
                        format!(
                            "sha256:{}",
                            hex::encode(Sha256::digest(stock_activation::RECOVERY_EVIDENCE))
                        ),
                    )
                };
            let payload = serde_json::json!({
                "contract": "rustok.core_update_launch",
                "launch_plan_digest": plan.launch_plan_digest,
                "drain_evidence_digest": plan.drain_receipt.evidence_digest,
                "rollout_id": plan.candidate.rollout_id,
                "predecessor_rollout_id": plan.predecessor.rollout_id,
                "distribution_release_id": plan.candidate.distribution_release_id,
                "artifact_digest": plan.candidate_artifact_digest,
                "node_id": plan.node_id,
                "actor_id": operator.actor_id,
                "policy_revision": plan.candidate.policy_revision,
                "placement": layout.placement(),
                "target": {
                    "system_identifier": row.try_get::<String>("", "system_identifier").unwrap(),
                    "database_oid": row.try_get::<i64>("", "database_oid").unwrap(),
                    "database_name": row.try_get::<String>("", "database_name").unwrap(),
                    "server_address": row.try_get::<String>("", "server_address").unwrap(),
                    "server_port": row.try_get::<i32>("", "server_port").unwrap(),
                },
                "operations_release_id": operations_release_id,
                "schema_evidence_digest": schema_digest,
                "recovery_evidence_digest": backup_digest,
                "signer_key_digest": format!("sha256:{}", hex::encode(Sha256::digest(public_key.as_bytes()))),
                "issued_at": now - chrono::Duration::seconds(1),
                "expires_at": now + chrono::Duration::seconds(120),
            });
            let payload_bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
            let proof = serde_json::json!({
                "payload": payload,
                "signature": STANDARD.encode(signer.sign(&payload_bytes).to_bytes()),
            });
            let evidence_path = scratch.path().join("native-update.json");
            std::fs::write(&evidence_path, serde_json::to_vec(&proof).unwrap()).unwrap();
            SignedSuccessorBootFixture {
                _scratch: scratch,
                layout,
                evidence_path,
                evidence_digest: format!("sha256:{}", hex::encode(Sha256::digest(payload_bytes))),
                public_key: STANDARD.encode(public_key.as_bytes()),
                operations_release_id,
            }
        }

        fn command(
            &self,
            proof: &SignedSuccessorBootFixture,
            endpoint: &url::Url,
            rollout: Uuid,
            node: &str,
            dispatch_key: Uuid,
        ) -> tokio::process::Command {
            use rustok_runtime::*;
            let mut command = self.runtime_command();
            command
                .arg(MANAGED_CORE_UPDATE_COMMAND)
                .env(MANAGED_CORE_UPDATE_LAUNCH_FILE_ENV, &proof.evidence_path)
                .env(MANAGED_CORE_UPDATE_SIGNER_ENV, &proof.public_key)
                .env(MANAGED_CORE_UPDATE_ROLLOUT_ENV, rollout.to_string())
                .env(MANAGED_CORE_UPDATE_DISPATCH_ENV, dispatch_key.to_string())
                .env(
                    MANAGED_CORE_UPDATE_OPS_ENV,
                    proof.operations_release_id.to_string(),
                )
                .env(MANAGED_CORE_UPDATE_EVIDENCE_ENV, &proof.evidence_digest)
                .env("RUSTOK_INSTANCE_ROOT", proof.layout.root())
                .env("RUSTOK_ARTIFACT_NODE_ID", node)
                .env("DATABASE_URL", endpoint.as_str())
                .env("DATABASE_AUTO_MIGRATE", "false")
                .env("RUSTOK_BINDING", "127.0.0.1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            command
        }

        async fn assert_wrong_database_denied(
            &self,
            proof: &SignedSuccessorBootFixture,
            plan: &super::ModuleStaticNativeLaunchPlan,
        ) {
            let mut wrong = self.endpoint.clone();
            assert!(wrong.path().starts_with("/native_boot_test_"));
            wrong.set_path("/postgres");
            let mut command = self.command(
                proof,
                &wrong,
                plan.candidate.rollout_id,
                &plan.node_id,
                Uuid::new_v4(),
            );
            let child = self.database.spawn_child(&mut command).unwrap();
            // Do not allow early EOF to bypass the database identity assertion.
            let pipe = child.take_stdin().await.unwrap();
            let outcome = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                child.wait_with_output_bounded(4 * 1024 * 1024),
            )
            .await
            .unwrap()
            .unwrap();
            drop(pipe);
            assert!(!outcome.status.success());
            assert!(outcome.stdout.is_empty());
            assert!(
                String::from_utf8_lossy(&outcome.stderr).contains("different PostgreSQL database"),
                "unexpected successor failure: {}",
                String::from_utf8_lossy(&outcome.stderr)
            );
        }

        async fn assert_exact_process_confirms_worker_admission(
            &self,
            proof: &SignedSuccessorBootFixture,
            work: &super::ModuleStaticNativeLaunchWorkItem,
            db: &sea_orm::DatabaseConnection,
            gate: &super::SeaOrmModuleStaticDistributionRolloutService<
                TestNativeMaintenanceGate,
                (),
            >,
            operator: &ModuleCommandContext,
            scenario: &str,
        ) {
            use super::*;
            use rustok_runtime::{ManagedUpdateTrafficAdmission, ManagedUpdateWorkerAdmission};
            use sha2::{Digest, Sha256};
            let approved = scenario != "unapproved-pipe";
            let stock = if scenario == "serving-active-pipe" {
                stock_activation::StockActivation::start(db, self, proof).await
            } else {
                None
            };
            use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
            let mut command = self.command(
                proof,
                &self.endpoint,
                work.candidate.rollout_id,
                &work.drain_receipt.node_id,
                work.dispatch_key,
            );
            let child = self.database.spawn_child(&mut command).unwrap();
            let pid = child.id().await.unwrap();
            let (mut pipe, stdout) = child.take_piped_io().await.unwrap();
            let mut reader = BufReader::new(stdout).take(4097);
            let mut reply = Vec::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(16),
                reader.read_until(b'\n', &mut reply),
            )
            .await
            .unwrap()
            .unwrap();
            if reply.is_empty() {
                let output = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    child.wait_with_output_bounded(4 * 1024 * 1024),
                )
                .await
                .unwrap()
                .unwrap();
                panic!(
                    "successor did not acknowledge boot: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            assert!(reply.len() <= 4096);
            let receipt: super::ModuleStaticNativeLaunchBootReceipt =
                serde_json::from_slice(&reply).unwrap();
            assert_eq!(receipt.process_id, pid);
            assert_eq!(receipt.dispatch_key, work.dispatch_key);
            assert_eq!(receipt.signed_evidence_digest, work.signed_evidence_digest);
            assert_eq!(receipt.artifact_digest, self.artifact_digest);
            assert!(child.try_wait().await.unwrap().is_none());
            assert!(
                tokio::net::TcpStream::connect(("127.0.0.1", self.port))
                    .await
                    .is_err(),
                "successor listened before worker admission"
            );
            let plan = gate.inspect_native_worker_plan(&receipt).await.unwrap();
            let mut context = operator.clone();
            context.idempotency_key = Uuid::new_v4();
            let frame = ManagedUpdateWorkerAdmission {
                launch_dispatch: receipt.dispatch_key,
                process_id: receipt.process_id,
                admission_key: context.idempotency_key,
                worker_evidence_digest: digest('9'),
            };
            if approved {
                let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
                db.execute_unprepared(
                    "CREATE TABLE fixture_worker_approvals (plan TEXT, evidence TEXT, actor TEXT)",
                )
                .await
                .unwrap();
                db.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "INSERT INTO fixture_worker_approvals VALUES ({}, {}, {})",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3)
                    ),
                    vec![
                        plan.plan_digest.clone().into(),
                        frame.worker_evidence_digest.clone().into(),
                        context.actor_id.to_string().into(),
                    ],
                ))
                .await
                .unwrap();
                assert_eq!(
                    gate.authorize_native_workers(ModuleStaticNativeWorkerAuthorizationCommand {
                        boot: receipt.clone(),
                        expected_plan_digest: plan.plan_digest.clone(),
                        worker_evidence_digest: frame.worker_evidence_digest.clone(),
                        expires_at: Utc::now() + chrono::Duration::seconds(20),
                        context,
                    })
                    .await
                    .unwrap(),
                    plan
                );
            }
            let request = frame.encode().unwrap();
            pipe.write_all(&request).await.unwrap();
            pipe.flush().await.unwrap();
            let mut ack = Vec::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(8),
                reader.read_until(b'\n', &mut ack),
            )
            .await
            .unwrap()
            .unwrap();
            if approved {
                assert_eq!(ack, request);
                assert_eq!(child.id().await, Some(pid));
                assert!(child.try_wait().await.unwrap().is_none());
                assert!(matches!(
                    consume_native_worker_admission(
                        db,
                        ModuleStaticNativeWorkerConsumeCommand {
                            boot: receipt.clone(),
                            admission_key: frame.admission_key,
                            worker_evidence_digest: frame.worker_evidence_digest.clone(),
                        },
                        |_| panic!("real child has already consumed the decision")
                    )
                    .await,
                    Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
                ));
                self.wait_for_application_ready(&child).await;
                let client = reqwest::Client::builder()
                    .no_proxy()
                    .timeout(std::time::Duration::from_secs(3))
                    .build()
                    .unwrap();
                let business = format!("http://127.0.0.1:{}/api/auth/me", self.port);
                assert_eq!(
                    client.get(&business).send().await.unwrap().status(),
                    reqwest::StatusCode::SERVICE_UNAVAILABLE
                );
                let response = client
                    .get(format!("http://127.0.0.1:{}/health/ready", self.port))
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status(), reqwest::StatusCode::OK);
                let body = response.bytes().await.unwrap();
                let status =
                    match serde_json::from_slice::<serde_json::Value>(&body).unwrap()["status"]
                        .as_str()
                    {
                        Some("ok") => ModuleStaticNativeReadinessStatus::Ok,
                        Some("degraded") => ModuleStaticNativeReadinessStatus::Degraded,
                        other => panic!("unexpected ready aggregate: {other:?}"),
                    };
                let observation = ModuleStaticNativeReadinessObservation {
                    boot: receipt,
                    worker_admission_key: frame.admission_key,
                    loopback_port: self.port,
                    checked_at: Utc::now(),
                    status,
                    response_digest: format!("sha256:{}", hex::encode(Sha256::digest(&body))),
                };
                let plan = gate
                    .inspect_native_traffic_plan(&observation)
                    .await
                    .unwrap();
                let mut context = operator.clone();
                context.idempotency_key = Uuid::new_v4();
                let traffic = ManagedUpdateTrafficAdmission {
                    launch_dispatch: frame.launch_dispatch,
                    process_id: pid,
                    worker_admission_key: frame.admission_key,
                    decision_key: context.idempotency_key,
                    attestation_digest: digest('c'),
                    loopback_port: self.port,
                };
                let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
                db.execute_unprepared(
                    "CREATE TABLE fixture_traffic_approvals (plan TEXT, attestation TEXT, operator TEXT)"
                ).await.unwrap();
                db.execute_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!(
                        "INSERT INTO fixture_traffic_approvals VALUES ({}, {}, {})",
                        backend.placeholder(1),
                        backend.placeholder(2),
                        backend.placeholder(3)
                    ),
                    vec![
                        plan.plan_digest.clone().into(),
                        traffic.attestation_digest.clone().into(),
                        context.actor_id.to_string().into(),
                    ],
                ))
                .await
                .unwrap();
                let revoke = scenario == "revoked-pipe";
                let temporary_until =
                    observation.checked_at + chrono::Duration::seconds(if revoke { 8 } else { 3 });
                let local_boot = observation.boot.clone();
                gate.authorize_native_traffic(ModuleStaticNativeTrafficAuthorizationCommand {
                    expected_plan_digest: plan.plan_digest,
                    expires_at: temporary_until,
                    readiness: observation,
                    attestation_digest: traffic.attestation_digest.clone(),
                    context,
                })
                .await
                .unwrap();
                let encoded = traffic.encode().unwrap();
                pipe.write_all(&encoded).await.unwrap();
                pipe.flush().await.unwrap();
                ack.clear();
                tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    reader.read_until(b'\n', &mut ack),
                )
                .await
                .unwrap()
                .unwrap();
                assert_eq!(ack, encoded);
                let serving_health = format!("http://127.0.0.1:{}/health", self.port);
                assert_eq!(
                    client.get(&serving_health).send().await.unwrap().status(),
                    reqwest::StatusCode::OK,
                    "business-gated health must open on V"
                );
                let admitted = client.get(&business).send().await.unwrap().status();
                assert_ne!(admitted, reqwest::StatusCode::SERVICE_UNAVAILABLE);
                assert!(
                    admitted.is_client_error(),
                    "authorization still applies: {admitted}"
                );
                let serving = scenario.starts_with("serving-");
                if serving {
                    self.assert_serving_handoff(
                        db,
                        gate,
                        operator,
                        work,
                        local_boot,
                        &frame,
                        &traffic,
                        temporary_until,
                        scenario == "serving-revoked-pipe" || scenario == "serving-active-pipe",
                        scenario == "serving-active-pipe",
                        stock.as_ref(),
                        &mut pipe,
                        &mut reader,
                    )
                    .await;
                } else if revoke {
                    crate::SeaOrmSecurityEpochStore::advance(
                        db,
                        "revoke live traffic fixture",
                        Utc::now(),
                    )
                    .await
                    .unwrap();
                }
                tokio::time::timeout(
                    std::time::Duration::from_secs(if revoke {
                        3
                    } else if serving {
                        7
                    } else {
                        5
                    }),
                    async {
                        loop {
                            if client.get(&business).send().await.unwrap().status()
                                == reqwest::StatusCode::SERVICE_UNAVAILABLE
                            {
                                break;
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        }
                    },
                )
                .await
                .unwrap();
                assert_eq!(
                    client.get(&serving_health).send().await.unwrap().status(),
                    reqwest::StatusCode::SERVICE_UNAVAILABLE,
                    "business health must close with the window"
                );
                let diagnostics = format!("http://127.0.0.1:{}/health/ready", self.port);
                assert_eq!(
                    client.get(diagnostics).send().await.unwrap().status(),
                    reqwest::StatusCode::OK,
                    "diagnostics stay available with business closed"
                );
                assert_eq!(child.id().await, Some(pid));
                drop(pipe);
                assert!(
                    tokio::time::timeout(
                        std::time::Duration::from_secs(15),
                        child.wait_with_output_bounded(4 * 1024 * 1024),
                    )
                    .await
                    .unwrap()
                    .unwrap()
                    .status
                    .success()
                );
                assert!(
                    tokio::net::TcpStream::connect(("127.0.0.1", self.port))
                        .await
                        .is_err(),
                    "successor listener remained after EOF"
                );
            } else {
                assert!(ack.is_empty());
                let failed = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    child.wait_with_output_bounded(4 * 1024 * 1024),
                )
                .await
                .unwrap()
                .unwrap();
                drop(pipe);
                assert!(!failed.status.success());
                assert!(
                    String::from_utf8_lossy(&failed.stderr)
                        .contains("no current matching worker admission")
                );
            }
            if let Some(stock) = stock {
                stock.stop_controller().await;
            }
        }
        async fn assert_serving_handoff(
            &self,
            db: &sea_orm::DatabaseConnection,
            gate: &super::SeaOrmModuleStaticDistributionRolloutService<
                TestNativeMaintenanceGate,
                (),
            >,
            operator: &ModuleCommandContext,
            work: &super::ModuleStaticNativeLaunchWorkItem,
            boot: super::ModuleStaticNativeLaunchBootReceipt,
            workers: &rustok_runtime::ManagedUpdateWorkerAdmission,
            traffic: &rustok_runtime::ManagedUpdateTrafficAdmission,
            temporary_until: chrono::DateTime<Utc>,
            revoke: bool,
            activate: bool,
            stock: Option<&stock_activation::StockActivation>,
            pipe: &mut tokio::process::ChildStdin,
            output: &mut (impl tokio::io::AsyncBufRead + Unpin),
        ) {
            use super::*;
            use rustok_runtime::ManagedUpdateServingAdmission;
            use sha2::{Digest, Sha256};
            use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
            use tokio::net::{TcpListener, TcpStream};

            assert!(self.endpoint.path().starts_with("/native_boot_test_"));
            let ingress = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let entry_port = ingress.local_addr().unwrap().port();
            let backend_port = self.port;
            // A test-owned bridge, kept in place to observe the application
            // across both expiry boundaries. This is not the stock agent.
            let bridge = tokio::spawn(async move {
                let mut handlers = tokio::task::JoinSet::new();
                loop {
                    tokio::select! {
                        _ = handlers.join_next(), if !handlers.is_empty() => {},
                        accepted = ingress.accept() => {
                            let (mut source, _) = accepted.unwrap();
                            handlers.spawn(async move {
                                if let Ok(mut target) = TcpStream::connect(("127.0.0.1", backend_port)).await
                                    && let Err(error) = tokio::io::copy_bidirectional(&mut source, &mut target).await
                                {
                                    tracing::debug!(%error, "Test-owned lease bridge connection ended");
                                }
                            });
                        }
                    }
                }
            });
            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(2))
                .build()
                .unwrap();
            let measure = |publication_key, dispatch_key| {
                let client = client.clone();
                let rollout_id = boot.rollout_id;
                let process_id = boot.process_id;
                async move {
                    let response = client
                        .get(format!("http://127.0.0.1:{entry_port}/health"))
                        .send()
                        .await
                        .unwrap();
                    assert_eq!(response.status(), reqwest::StatusCode::OK);
                    let business = response.bytes().await.unwrap();
                    let response = client
                        .get(format!("http://127.0.0.1:{entry_port}/health/ready"))
                        .send()
                        .await
                        .unwrap();
                    assert_eq!(response.status(), reqwest::StatusCode::OK);
                    let ready = response.bytes().await.unwrap();
                    let status = serde_json::from_slice::<serde_json::Value>(&ready).unwrap();
                    let readiness_status = match status["status"].as_str() {
                        Some("ok") => ModuleStaticNativeReadinessStatus::Ok,
                        Some("degraded") => ModuleStaticNativeReadinessStatus::Degraded,
                        other => panic!("unexpected readiness {other:?}"),
                    };
                    ModuleStaticNativeIngressObservation {
                        rollout_id,
                        publication_key,
                        dispatch_key,
                        process_id,
                        ingress_port: entry_port,
                        backend_port,
                        checked_at: Utc::now(),
                        serving_body_digest: format!(
                            "sha256:{}",
                            hex::encode(Sha256::digest(business))
                        ),
                        readiness_body_digest: format!(
                            "sha256:{}",
                            hex::encode(Sha256::digest(ready))
                        ),
                        readiness_status,
                    }
                }
            };
            let backend = SupportedBackend::new(db.get_database_backend()).unwrap();
            let app_traffic = ModuleStaticNativeTrafficCommand {
                boot: boot.clone(),
                worker_admission_key: workers.admission_key,
                decision_key: traffic.decision_key,
                attestation_digest: traffic.attestation_digest.clone(),
                loopback_port: self.port,
            };
            let plan = gate
                .inspect_native_ingress_plan(&app_traffic, entry_port)
                .await
                .unwrap();
            let mut context = operator.clone();
            context.idempotency_key = Uuid::new_v4();
            let publication = context.idempotency_key;
            let dispatch = Uuid::new_v4();
            db.execute_unprepared(
                "CREATE TABLE fixture_ingress_approvals (plan TEXT, proof TEXT, actor TEXT);
                 CREATE TABLE fixture_serving_approvals (proof TEXT, actor TEXT)",
            )
            .await
            .unwrap();
            db.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO fixture_ingress_approvals VALUES ({}, {}, {})",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3)
                ),
                vec![
                    plan.plan_digest.clone().into(),
                    digest('d').into(),
                    context.actor_id.to_string().into(),
                ],
            ))
            .await
            .unwrap();
            gate.authorize_native_ingress(ModuleStaticNativeIngressAuthorizationCommand {
                traffic: app_traffic,
                ingress_port: entry_port,
                expected_plan_digest: plan.plan_digest,
                expires_at: temporary_until - chrono::Duration::milliseconds(50),
                evidence_digest: digest('d'),
                context: context.clone(),
            })
            .await
            .unwrap();
            let executor_id = plan.traffic.workers.executor_actor_id;
            let executor = SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
                db.clone(),
                ControlPlaneInfrastructure::default(),
            );
            executor
                .claim_native_ingress(ModuleStaticNativeIngressClaimCommand {
                    rollout_id: work.candidate.rollout_id,
                    publication_key: publication,
                    dispatch_key: dispatch,
                    node_id: boot.node_id.clone(),
                    actor_id: executor_id,
                })
                .await
                .unwrap()
                .unwrap();
            let observed = executor
                .record_native_ingress(ModuleStaticNativeIngressObservationCommand {
                    observation: measure(publication, dispatch).await,
                    node_id: boot.node_id.clone(),
                    actor_id: executor_id,
                })
                .await
                .unwrap();
            context.idempotency_key = Uuid::new_v4();
            db.execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO fixture_serving_approvals VALUES ({}, {})",
                    backend.placeholder(1),
                    backend.placeholder(2)
                ),
                vec![digest('e').into(), context.actor_id.to_string().into()],
            ))
            .await
            .unwrap();
            let first = gate
                .authorize_native_serving(ModuleStaticNativeServingAuthorizationCommand {
                    ingress: observed,
                    executor_id,
                    node_id: boot.node_id.clone(),
                    evidence_digest: digest('e'),
                    authorized_until: Utc::now() + chrono::Duration::seconds(20),
                    context,
                })
                .await
                .unwrap();
            let handoff = ManagedUpdateServingAdmission {
                launch_dispatch: boot.dispatch_key,
                process_id: boot.process_id,
                traffic_decision_key: traffic.decision_key,
                lease_key: first.lease_key,
                loopback_port: self.port,
            }
            .encode()
            .unwrap();
            pipe.write_all(&handoff).await.unwrap();
            pipe.flush().await.unwrap();
            let mut reply = Vec::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                output.read_until(b'\n', &mut reply),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(reply, handoff);
            // Check continuously through the bridge across the old cutoff.
            let business = format!("http://127.0.0.1:{entry_port}/api/auth/me");
            let through = |until| {
                let client = client.clone();
                let business = business.clone();
                async move {
                    loop {
                        let code = client.get(&business).send().await.unwrap().status();
                        assert!(
                            code.is_client_error(),
                            "business gate was interrupted at {code}"
                        );
                        if Utc::now() >= until {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
                    }
                }
            };
            through(temporary_until + chrono::Duration::milliseconds(100)).await;
            let next = executor
                .renew_native_serving(ModuleStaticNativeServingRenewCommand {
                    lease_key: first.lease_key,
                    expected_generation: first.generation,
                    observation: measure(publication, dispatch).await,
                    node_id: boot.node_id,
                    executor_id,
                })
                .await
                .unwrap();
            assert!(next.expires_at > first.expires_at);
            if activate {
                if let Some(stock) = stock {
                    stock.activate(db, operator, &next).await;
                } else {
                    verify_activation_cutover(db, gate, operator, &next).await;
                }
                through(Utc::now() + chrono::Duration::milliseconds(600)).await;
                let after = executor
                    .renew_native_serving(ModuleStaticNativeServingRenewCommand {
                        lease_key: next.lease_key,
                        expected_generation: next.generation,
                        observation: measure(publication, dispatch).await,
                        node_id: next.bridge.boot.node_id.clone(),
                        executor_id,
                    })
                    .await
                    .unwrap();
                assert_eq!(after.generation, next.generation + 1);
                assert!(after.expires_at > next.expires_at);
            }
            through(first.expires_at + chrono::Duration::milliseconds(100)).await;
            if revoke {
                crate::SeaOrmSecurityEpochStore::advance(
                    db,
                    "revoke app serving fixture",
                    Utc::now(),
                )
                .await
                .unwrap();
            }
            let withdrawal_wait = if revoke { 2 } else { 6 };
            tokio::time::timeout(std::time::Duration::from_secs(withdrawal_wait), async {
                loop {
                    if client.get(&business).send().await.unwrap().status()
                        == reqwest::StatusCode::SERVICE_UNAVAILABLE
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap();
            bridge.abort();
            assert!(bridge.await.is_err_and(|error| error.is_cancelled()));
        }
    }

    async fn insert_staging_test_build(
        tx: &sea_orm::DatabaseTransaction,
        release: &mut ModuleStaticDistributionRelease,
        artifact_digest: String,
    ) {
        use crate::distribution::{
            ModuleStaticDistributionCompletionCommand, ModuleStaticDistributionCompletionOutcome,
            ModuleStaticDistributionRoleArtifact, module_static_distribution_composition_digest,
        };

        let source_digest = artifact_digest.clone();
        let source_reference = format!("cas://{source_digest}");
        let toolchain_digest = digest('e');
        let build_target = "fixture-target";
        release.composition_digest = module_static_distribution_composition_digest(
            &source_reference,
            &source_digest,
            &toolchain_digest,
            build_target,
            &[],
        )
        .unwrap();
        let evidence = &mut release.evidence;
        evidence.roles = vec![ModuleStaticDistributionRoleArtifact {
            role: ModuleStaticDistributionRole::Monolith,
            artifact_digest,
        }];
        evidence.role_set_digest =
            ModuleStaticDistributionBuildEvidence::role_set_digest(&evidence.roles).unwrap();
        let completion = ModuleStaticDistributionCompletionCommand {
            claim_id: Uuid::new_v4(),
            runner_id: "fixture-builder".into(),
            distribution_build_id: release.distribution_build_id,
            composition_revision: release.composition_revision,
            composition_digest: release.composition_digest.clone(),
            outcome: ModuleStaticDistributionCompletionOutcome::Succeeded {
                evidence: Box::new(evidence.clone()),
            },
        };
        let completion_digest = super::digest_json(&completion).unwrap();
        let backend = super::SupportedBackend::new(tx.get_database_backend()).unwrap();
        let parameter = |n| backend.placeholder(n);
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("INSERT INTO module_static_distribution_builds (
                 distribution_build_id, composition_revision, composition_digest,
                 platform_source_reference, platform_source_digest, toolchain_digest, build_target,
                 status, requested_by, attempt_count, active_claim_id, claimed_by,
                 bundle_reference, bundle_root_digest, role_set_digest, role_artifacts_json,
                 sbom_reference, sbom_digest, provenance_reference, provenance_digest,
                 signature_reference, signature_digest, test_evidence_reference, test_evidence_digest,
                 completion_digest, completed_at
             ) VALUES ({0}, {1}, {2}, {3}, {4}, {5}, {6}, 'succeeded', {7}, 1, {8}, {9},
                       {10}, {11}, {12}, {13}, {14}, {15}, {16}, {17}, {18}, {19}, {20}, {21}, {22},
                       CURRENT_TIMESTAMP)",
                parameter(1), parameter(2), parameter(3), parameter(4), parameter(5),
                parameter(6), parameter(7), parameter(8), parameter(9), parameter(10),
                parameter(11), parameter(12), parameter(13), parameter(14), parameter(15),
                parameter(16), parameter(17), parameter(18), parameter(19), parameter(20),
                parameter(21), parameter(22), parameter(23)),

            vec![
                backend.uuid_value(release.distribution_build_id),
                i64::try_from(release.composition_revision).unwrap().into(),
                release.composition_digest.clone().into(),
                source_reference.into(),
                source_digest.into(),
                toolchain_digest.into(),
                build_target.into(),
                backend.uuid_value(release.admitted_by),
                backend.uuid_value(completion.claim_id),
                completion.runner_id.into(),
                evidence.bundle_reference.clone().into(),
                evidence.bundle_root_digest.clone().into(),
                evidence.role_set_digest.clone().into(),
                serde_json::to_string(&evidence.roles).unwrap().into(),
                evidence.sbom_reference.clone().into(),
                evidence.sbom_digest.clone().into(),
                evidence.provenance_reference.clone().into(),
                evidence.provenance_digest.clone().into(),
                evidence.signature_reference.clone().into(),
                evidence.signature_digest.clone().into(),
                evidence.test_evidence_reference.clone().into(),
                evidence.test_evidence_digest.clone().into(),
                completion_digest.into(),
            ],
        ))
        .await
        .unwrap();
    }

    #[test]
    fn native_replacement_retains_only_the_exact_active_monolith_during_staging() {
        use super::{ModuleStaticDistributionRolloutAssignment, is_staging_native_replacement};
        use ModuleReconciliationPhase::{Active, Failed, Healthy, Pending, Prepared};
        use ModuleStaticDistributionRolloutStatus::{Activating, Converged, Preparing};

        let mut old = rollout_fixture(Converged, Uuid::new_v4());
        old.assignments
            .push(ModuleStaticDistributionRolloutAssignment {
                node_id: "node-a".into(),
                role: ModuleStaticDistributionRole::Monolith,
                candidate_artifact_digest: digest('a'),
                predecessor_artifact_digest: None,
                ordinal: 0,
                observation_revision: 3,
                phase: Active,
                health_evidence: None,
                failure: None,
                reported_by: None,
                last_report_digest: None,
                active_claim_id: None,
                claimed_by_agent: None,
                claim_expires_at: None,
            });
        let mut desired = rollout_fixture(Preparing, Uuid::new_v4());
        desired.rollout_revision = 2;
        desired.predecessor_rollout_id = Some(old.rollout_id);
        let mut candidate = old.assignments[0].clone();
        candidate.candidate_artifact_digest = digest('b');
        candidate.predecessor_artifact_digest = Some(digest('a'));
        desired.assignments.push(candidate);

        for (status, phase, revision, retained) in [
            (Preparing, Pending, 0, true),
            (Preparing, Prepared, 1, true),
            (
                ModuleStaticDistributionRolloutStatus::Failed,
                Failed,
                1,
                true,
            ),
            (Activating, Healthy, 2, false),
            (
                ModuleStaticDistributionRolloutStatus::Failed,
                Failed,
                2,
                false,
            ),
        ] {
            desired.status = status;
            desired.assignments[0].phase = phase;
            desired.assignments[0].observation_revision = revision;
            assert_eq!(is_staging_native_replacement(&desired, &old), retained);
        }

        desired.status = Preparing;
        desired.assignments[0].phase = Prepared;
        desired.assignments[0].observation_revision = 1;
        desired.transition_kind = ModuleStaticDistributionTransitionKind::Recovery;
        assert!(!is_staging_native_replacement(&desired, &old));
        desired.transition_kind = ModuleStaticDistributionTransitionKind::Update;

        desired.assignments[0].predecessor_artifact_digest = Some(digest('c'));
        assert!(!is_staging_native_replacement(&desired, &old));
        desired.assignments[0].predecessor_artifact_digest = Some(digest('a'));

        desired.assignments[0].node_id = "node-b".into();
        assert!(!is_staging_native_replacement(&desired, &old));
        desired.assignments[0].node_id = "node-a".into();

        old.rollout_revision = 2;
        assert!(!is_staging_native_replacement(&desired, &old));
        old.rollout_revision = 1;

        let mut extra_role = desired.assignments[0].clone();
        extra_role.role = ModuleStaticDistributionRole::Worker;
        desired.assignments.push(extra_role);
        assert!(!is_staging_native_replacement(&desired, &old));
    }

    #[test]
    fn native_replacement_stays_preparation_only_even_without_observed_predecessor() {
        use super::ClaimScope;
        use ModuleReconciliationPhase::{Active, Failed, Healthy, Pending, Prepared};
        use ModuleStaticDistributionRolloutStatus::{Activating, Degraded, Preparing};

        let mut rollout = rollout_fixture(Preparing, Uuid::new_v4());
        assert!(
            ClaimScope::Native
                .for_rollout(&rollout)
                .validate_report_transition(Prepared, Healthy, Preparing)
                .is_ok()
        );
        rollout.rollout_revision = 2;
        assert!(rollout.predecessor_rollout_id.is_none());
        let scope = ClaimScope::Native.for_rollout(&rollout);
        assert_eq!(scope.phases(Preparing), "('pending')");
        assert_eq!(scope.phases(Degraded), "('pending', 'failed')");
        assert!(!scope.permits_rollout(Activating));
        assert!(
            scope
                .validate_report_transition(Pending, Prepared, Preparing)
                .is_ok()
        );
        assert!(
            scope
                .validate_report_transition(Failed, Prepared, Degraded)
                .is_ok()
        );
        assert!(
            scope
                .validate_report_transition(Prepared, Healthy, Preparing)
                .is_err()
        );
        assert!(
            scope
                .validate_report_transition(Healthy, Active, Activating)
                .is_err()
        );
        assert!(
            scope
                .validate_report_transition(Prepared, Failed, Preparing)
                .is_err()
        );

        rollout.rollout_revision = 1;
        rollout.transition_kind = ModuleStaticDistributionTransitionKind::Recovery;
        assert_eq!(
            ClaimScope::Native.for_rollout(&rollout).phases(Preparing),
            "('pending')"
        );
    }

    #[test]
    fn topology_digest_binds_each_role_digest_on_the_same_node() {
        let node_id = "portable-instance-a".to_string();
        let first = vec![
            ModuleStaticDistributionAssignment {
                node_id: node_id.clone(),
                role: ModuleStaticDistributionRole::Api,
                candidate_artifact_digest: format!("sha256:{}", "a".repeat(64)),
            },
            ModuleStaticDistributionAssignment {
                node_id,
                role: ModuleStaticDistributionRole::Worker,
                candidate_artifact_digest: format!("sha256:{}", "b".repeat(64)),
            },
        ];
        let mut changed = first.clone();
        changed[1].candidate_artifact_digest = format!("sha256:{}", "c".repeat(64));

        let first_digest =
            module_static_distribution_topology_digest("topology:portable-a", &first).unwrap();
        let changed_digest =
            module_static_distribution_topology_digest("topology:portable-a", &changed).unwrap();

        assert_ne!(first_digest, changed_digest);
    }

    fn rollout_fixture(
        status: ModuleStaticDistributionRolloutStatus,
        distribution_release_id: Uuid,
    ) -> ModuleStaticDistributionRollout {
        ModuleStaticDistributionRollout {
            rollout_id: Uuid::new_v4(),
            predecessor_rollout_id: None,
            distribution_release_id,
            transition_kind: ModuleStaticDistributionTransitionKind::Update,
            rollout_revision: 1,
            distribution_release_revision: 3,
            release_state_revision_at_request: 3,
            composition_revision: 1,
            composition_digest: digest('a'),
            bundle_reference: "registry.example/bundle".to_string(),
            bundle_root_digest: digest('b'),
            role_set_digest: digest('c'),
            executor_mode: ModuleStaticDistributionExecutorMode::StaticNative,
            topology_reference: "topology:portable-a".to_string(),
            topology_digest: digest('d'),
            policy_revision: "policy-1".to_string(),
            target_assignment_count: 1,
            status,
            requested_by: Uuid::new_v4(),
            failure: None,
            assignments: Vec::new(),
        }
    }

    fn release_record_fixture(
        distribution_release_id: Uuid,
        status: ModuleStaticDistributionReleaseStatus,
    ) -> ModuleStaticDistributionRelease {
        ModuleStaticDistributionRelease {
            distribution_release_id,
            distribution_build_id: Uuid::new_v4(),
            predecessor_release_id: None,
            release_revision: 3,
            composition_revision: 1,
            composition_digest: digest('a'),
            evidence: ModuleStaticDistributionBuildEvidence {
                bundle_reference: "registry.example/bundle".to_string(),
                bundle_root_digest: digest('b'),
                role_set_digest: digest('c'),
                roles: Vec::new(),
                sbom_reference: "sbom:test".to_string(),
                sbom_digest: digest('e'),
                provenance_reference: "provenance:test".to_string(),
                provenance_digest: digest('f'),
                signature_reference: "signature:test".to_string(),
                signature_digest: digest('0'),
                test_evidence_reference: "tests:test".to_string(),
                test_evidence_digest: digest('1'),
            },
            status,
            admitted_by: Uuid::new_v4(),
            admitted_at: Utc::now(),
            activated_at: None,
            superseded_at: None,
            revoked_by: None,
            revoked_at: None,
            revocation_reason: None,
            revocation_policy_revision: None,
            verified_at: Utc::now(),
            admission: ModuleStaticDistributionReleaseAdmission {
                verifier_identity: "verifier:test".to_string(),
                policy_revision: "policy-1".to_string(),
                evidence_reference: "evidence:test".to_string(),
                evidence_digest: digest('2'),
                signature_verified: true,
                provenance_verified: true,
                sbom_verified: true,
                test_evidence_verified: true,
                dependency_policy_verified: true,
            },
            items: Vec::new(),
        }
    }

    #[test]
    fn rollout_release_identity_uses_frozen_snapshot_before_convergence_and_active_head_after() {
        let release_id = Uuid::new_v4();
        let preparing =
            rollout_fixture(ModuleStaticDistributionRolloutStatus::Preparing, release_id);
        let pre_convergence_state = ModuleStaticDistributionReleaseState {
            revision: 3,
            active_release_id: Some(Uuid::new_v4()),
        };
        assert!(rollout_release_identity_valid(
            &preparing,
            &pre_convergence_state,
            &release_record_fixture(release_id, ModuleStaticDistributionReleaseStatus::Admitted,),
            None,
        ));
        // After the head moved, pre-convergence work is stale.
        assert!(!rollout_release_identity_valid(
            &preparing,
            &ModuleStaticDistributionReleaseState {
                revision: 4,
                active_release_id: Some(release_id),
            },
            &release_record_fixture(release_id, ModuleStaticDistributionReleaseStatus::Active,),
            None,
        ));

        let converged =
            rollout_fixture(ModuleStaticDistributionRolloutStatus::Converged, release_id);
        let post_convergence_state = ModuleStaticDistributionReleaseState {
            revision: 4,
            active_release_id: Some(release_id),
        };
        assert!(rollout_release_identity_valid(
            &converged,
            &post_convergence_state,
            &release_record_fixture(release_id, ModuleStaticDistributionReleaseStatus::Active,),
            None,
        ));
        let mut reconverging = converged.clone();
        reconverging.status = ModuleStaticDistributionRolloutStatus::Activating;
        assert!(rollout_release_identity_valid(
            &reconverging,
            &post_convergence_state,
            &release_record_fixture(release_id, ModuleStaticDistributionReleaseStatus::Active),
            None,
        ));
        // A later release taking the head retires drift observation.
        assert!(!rollout_release_identity_valid(
            &converged,
            &ModuleStaticDistributionReleaseState {
                revision: 5,
                active_release_id: Some(Uuid::new_v4()),
            },
            &release_record_fixture(release_id, ModuleStaticDistributionReleaseStatus::Active,),
            None,
        ));

        assert!(ModuleStaticDistributionRolloutStatus::Converged.is_claimable());
        assert!(ModuleStaticDistributionRolloutStatus::Degraded.is_claimable());
        assert!(!ModuleStaticDistributionRolloutStatus::Failed.is_claimable());
        assert!(!ModuleStaticDistributionRolloutStatus::Superseded.is_claimable());
    }

    #[test]
    fn node_agent_contract_rejects_unidentified_claims_and_reports() {
        assert!(matches!(
            validate_assignment_claim(&ModuleStaticDistributionAssignmentClaimCommand {
                node_id: "node-a".to_string(),
                agent_id: " ".to_string(),
            }),
            Err(ModuleStaticDistributionRolloutError::InvalidCommand)
        ));
        assert!(matches!(
            validate_assignment_heartbeat(&ModuleStaticDistributionAssignmentHeartbeatCommand {
                claim_id: Uuid::nil(),
                agent_id: "agent-a".to_string(),
            }),
            Err(ModuleStaticDistributionRolloutError::InvalidCommand)
        ));

        let report = ModuleStaticDistributionAssignmentReport {
            claim_id: Uuid::nil(),
            rollout_id: Uuid::new_v4(),
            node_id: "node-a".to_string(),
            role: ModuleStaticDistributionRole::Api,
            candidate_artifact_digest: digest('a'),
            expected_observation_revision: 0,
            phase: ModuleReconciliationPhase::Prepared,
            distribution_release_id: Uuid::new_v4(),
            distribution_release_revision: 1,
            composition_revision: 1,
            composition_digest: digest('b'),
            bundle_root_digest: digest('c'),
            role_set_digest: digest('d'),
            policy_revision: "policy-a".to_string(),
            executor_mode: crate::ModuleStaticDistributionExecutorMode::StaticNative,
            health_evidence: None,
            failure: None,
            agent_id: "agent-a".to_string(),
            idempotency_key: Uuid::new_v4(),
        };
        assert!(matches!(
            validate_report(&report),
            Err(ModuleStaticDistributionRolloutError::InvalidCommand)
        ));
    }

    #[test]
    fn rollout_command_requires_a_platform_scoped_context() {
        let command = ModuleStaticDistributionRolloutRequest {
            distribution_release_id: Uuid::new_v4(),
            expected_release_state_revision: 1,
            expected_distribution_release_revision: 1,
            expected_rollout_state_revision: 0,
            policy_revision: "policy-static-1".to_string(),
            installer_preparation_digest: None,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: Some(Uuid::new_v4()),
                trace_id: "test:static-distribution-rollout".to_string(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        };
        assert!(matches!(
            validate_request(&command),
            Err(ModuleStaticDistributionRolloutError::InvalidCommand)
        ));
    }

    #[tokio::test]
    async fn release_revocation_preserves_command_context_in_derived_rollout_event() {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("database");
        database
            .execute_unprepared(
                "CREATE TABLE module_static_distribution_releases (\
                    distribution_release_id TEXT PRIMARY KEY\
                 )",
            )
            .await
            .expect("release prerequisite");
        crate::migrations::m20260722_000035_static_distribution_rollouts::Migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("rollout schema");

        let release_id = Uuid::new_v4();
        let rollout_id = Uuid::new_v4();
        let context = ModuleCommandContext {
            actor_id: Uuid::new_v4(),
            tenant_id: None,
            trace_id: "test:static-distribution-revocation".to_string(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        };
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO module_static_distribution_releases (distribution_release_id) VALUES (?1)"
                    .to_string(),
                vec![release_id.to_string().into()],
            ))
            .await
            .expect("release fixture");
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO module_static_distribution_rollouts (\
                    rollout_id, distribution_release_id, transition_kind, rollout_revision, \
                    distribution_release_revision, release_state_revision_at_request, \
                    composition_revision, composition_digest, bundle_reference, bundle_root_digest, \
                    role_set_digest, executor_mode, topology_reference, topology_digest, \
                    policy_revision, target_assignment_count, status, requested_by\
                 ) VALUES (\
                    ?1, ?2, 'update', 1, 1, 1, 1, ?3, 'cas://bundle', ?4, ?5, \
                    'static_native', 'topology:one', ?6, 'policy-current', 1, 'preparing', ?7\
                 )"
                    .to_string(),
                vec![
                    rollout_id.to_string().into(),
                    release_id.to_string().into(),
                    digest('a').into(),
                    digest('b').into(),
                    digest('c').into(),
                    digest('d').into(),
                    context.actor_id.to_string().into(),
                ],
            ))
            .await
            .expect("rollout fixture");
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO module_static_distribution_rollout_assignments (\
                    rollout_id, node_id, role, candidate_artifact_digest, ordinal, phase\
                 ) VALUES (?1, 'node-a', 'api', ?2, 0, 'pending')"
                    .to_string(),
                vec![rollout_id.to_string().into(), digest('e').into()],
            ))
            .await
            .expect("assignment fixture");
        database
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_static_distribution_rollout_state \
                 SET revision = 1, desired_rollout_id = ?1 WHERE state_id = 'current'"
                    .to_string(),
                vec![rollout_id.to_string().into()],
            ))
            .await
            .expect("rollout state fixture");

        let event_writer = CapturingEventWriter::default();
        let infrastructure = ControlPlaneInfrastructure::default()
            .with_transactional_event_writer(Arc::new(event_writer.clone()));
        let transaction = database.begin().await.expect("transaction");
        revoke_rollouts_for_release(
            &transaction,
            &infrastructure,
            release_id,
            &ModuleStaticDistributionReleaseState {
                revision: 1,
                active_release_id: None,
            },
            &context,
            "policy-revoked",
        )
        .await
        .expect("revoke rollouts");
        transaction.commit().await.expect("commit");

        let events = event_writer
            .0
            .lock()
            .expect("capturing event writer lock")
            .clone();
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.actor_id, Some(context.actor_id));
        assert_eq!(event.correlation_id, context.correlation_id);
        assert_eq!(event.trace_id.as_deref(), Some(context.trace_id.as_str()));

        let row = database
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT status FROM module_static_distribution_rollouts".to_string(),
            ))
            .await
            .expect("status query")
            .expect("status row");
        let status: String = row.try_get("", "status").expect("status");
        assert_eq!(status, "failed");

        // A failed desired head may still reference a now-revoked release
        // in an existing ledger. Clear it without changing its recorded
        // failure or emitting a second fictitious status transition.
        database.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_static_distribution_rollout_state SET desired_rollout_id=?1 WHERE state_id='current'",
            vec![rollout_id.to_string().into()],
        )).await.unwrap();
        let transaction = database.begin().await.unwrap();
        revoke_rollouts_for_release(
            &transaction,
            &infrastructure,
            release_id,
            &ModuleStaticDistributionReleaseState {
                revision: 1,
                active_release_id: None,
            },
            &context,
            "policy-revoked",
        )
        .await
        .unwrap();
        transaction.commit().await.unwrap();
        let state = super::load_rollout_state(&database, false).await.unwrap();
        assert!(state.desired_id.is_none());
        assert!(state.observed_id.is_none());
        assert_eq!(state.revision, 3);
        assert_eq!(event_writer.0.lock().unwrap().len(), 1);
        let transaction = database.begin().await.unwrap();
        assert_eq!(super::next_rollout_revision(&transaction).await.unwrap(), 2);
        transaction.commit().await.unwrap();

        // Seed a different release and an in-flight recovery whose exact
        // source rollout was previously retained. Revoking its source
        // must clear the desired head, despite a different target release.
        let recovery = Uuid::new_v4();
        let target_release = Uuid::new_v4();
        database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO module_static_distribution_releases (distribution_release_id) VALUES (?1)", [target_release.to_string().into()])).await.unwrap();
        database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO module_static_distribution_rollouts (
                rollout_id, predecessor_rollout_id, distribution_release_id, transition_kind, rollout_revision,
                distribution_release_revision, release_state_revision_at_request, composition_revision,
                composition_digest, bundle_reference, bundle_root_digest, role_set_digest, executor_mode,
                topology_reference, topology_digest, policy_revision, target_assignment_count, status, requested_by)
             SELECT ?1, rollout_id, ?2, 'recovery', 2, distribution_release_revision,
                release_state_revision_at_request, composition_revision, composition_digest, bundle_reference,
                bundle_root_digest, role_set_digest, executor_mode, topology_reference, topology_digest,
                policy_revision, target_assignment_count, 'preparing', requested_by
             FROM module_static_distribution_rollouts WHERE rollout_id = ?3",
            [recovery.to_string().into(), target_release.to_string().into(), rollout_id.to_string().into()])).await.unwrap();
        database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "INSERT INTO module_static_distribution_rollout_assignments (rollout_id, node_id, role, candidate_artifact_digest, ordinal, phase)
             SELECT ?1, node_id, role, candidate_artifact_digest, ordinal, 'pending' FROM module_static_distribution_rollout_assignments WHERE rollout_id = ?2",
            [recovery.to_string().into(), rollout_id.to_string().into()])).await.unwrap();
        database.execute_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
            "UPDATE module_static_distribution_rollout_state SET desired_rollout_id = ?1, revision = 4 WHERE state_id = 'current'", [recovery.to_string().into()])).await.unwrap();
        // An unrelated revocation also invalidates the frozen revision, but
        // must retain the failed desired head and avoid pretending its target
        // was revoked. Roll back the isolated scenario before testing source.
        let transaction = database.begin().await.unwrap();
        let unrelated_events = ControlPlaneInfrastructure::default()
            .with_transactional_event_writer(Arc::new(CapturingEventWriter::default()));
        revoke_rollouts_for_release(
            &transaction,
            &unrelated_events,
            Uuid::new_v4(),
            &ModuleStaticDistributionReleaseState {
                revision: 1,
                active_release_id: None,
            },
            &context,
            "policy-revoked",
        )
        .await
        .unwrap();
        assert_eq!(
            super::load_rollout_state(&transaction, false)
                .await
                .unwrap()
                .desired_id,
            Some(recovery)
        );
        assert_eq!(
            super::load_rollout(&transaction, recovery, false)
                .await
                .unwrap()
                .failure
                .unwrap()
                .code,
            "release_state_changed"
        );
        transaction.rollback().await.unwrap();
        let transaction = database.begin().await.unwrap();
        revoke_rollouts_for_release(
            &transaction,
            &infrastructure,
            release_id,
            &ModuleStaticDistributionReleaseState {
                revision: 1,
                active_release_id: None,
            },
            &context,
            "policy-revoked",
        )
        .await
        .unwrap();
        transaction.commit().await.unwrap();
        assert!(
            super::load_rollout_state(&database, false)
                .await
                .unwrap()
                .desired_id
                .is_none()
        );
        let failed = super::load_rollout(&database, recovery, false)
            .await
            .unwrap();
        assert_eq!(failed.status, ModuleStaticDistributionRolloutStatus::Failed);
        assert_eq!(failed.failure.unwrap().code, "release_revoked");
        // The next sequence is independent of the now-null desired head.
        let transaction = database.begin().await.unwrap();
        assert_eq!(super::next_rollout_revision(&transaction).await.unwrap(), 3);
        transaction.commit().await.unwrap();
    }

    #[derive(Clone, Default)]
    struct RolloutAuthorityProbe {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        deny_at: Arc<std::sync::atomic::AtomicUsize>,
    }
    impl RolloutAuthorityProbe {
        fn check(&self) -> Result<(), ModuleStaticDistributionRolloutError> {
            use std::sync::atomic::Ordering::SeqCst;
            let call = self.calls.fetch_add(1, SeqCst) + 1;
            if call == self.deny_at.load(SeqCst) {
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
                    "fixture authority expired".into(),
                ))
            } else {
                Ok(())
            }
        }
        fn deny_on(&self, call: usize) {
            use std::sync::atomic::Ordering::SeqCst;
            self.calls.store(0, SeqCst);
            self.deny_at.store(call, SeqCst);
        }
    }
    #[async_trait]
    impl super::ModuleStaticDistributionRolloutAuthorizer for RolloutAuthorityProbe {
        async fn authorize_request(
            &self,
            _: &sea_orm::DatabaseTransaction,
            _: &ModuleStaticDistributionRolloutRequest,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            self.check()
        }
        async fn authorize_report(
            &self,
            _: &sea_orm::DatabaseTransaction,
            _: &ModuleStaticDistributionAssignmentReport,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            self.check()
        }
        async fn authorize_assignment_claim(
            &self,
            _: &sea_orm::DatabaseTransaction,
            _: &ModuleStaticDistributionAssignmentClaimCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            self.check()
        }
        async fn authorize_assignment_heartbeat(
            &self,
            _: &sea_orm::DatabaseTransaction,
            _: &ModuleStaticDistributionAssignmentHeartbeatCommand,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            self.check()
        }
        async fn authorize_recovery(
            &self,
            _: &sea_orm::DatabaseTransaction,
            _: &super::ModuleStaticDistributionRecoveryRequest,
        ) -> Result<(), ModuleStaticDistributionRolloutError> {
            self.check()
        }
    }
    #[derive(Clone)]
    struct RolloutProbeTopology(Option<Arc<tokio::sync::Barrier>>);
    #[async_trait]
    impl super::ModuleStaticDistributionTopologyResolver for RolloutProbeTopology {
        async fn resolve(
            &self,
            release: &ModuleStaticDistributionRelease,
            _: &str,
        ) -> Result<
            super::ModuleStaticDistributionTopologySnapshot,
            super::ModuleStaticDistributionTopologyResolveError,
        > {
            if let Some(barrier) = &self.0 {
                barrier.wait().await;
            }
            let assignments = release
                .evidence
                .roles
                .iter()
                .map(|role| ModuleStaticDistributionAssignment {
                    node_id: "fixture-node".into(),
                    role: role.role,
                    candidate_artifact_digest: role.artifact_digest.clone(),
                })
                .collect::<Vec<_>>();
            let topology_reference = "fixture:rollout".to_string();
            let topology_digest =
                module_static_distribution_topology_digest(&topology_reference, &assignments)
                    .unwrap();
            Ok(super::ModuleStaticDistributionTopologySnapshot {
                topology_reference,
                topology_digest,
                assignments,
            })
        }
    }

    async fn admitted_rollout_probe(
        db: &sea_orm::DatabaseConnection,
        hash: char,
    ) -> ModuleStaticDistributionRolloutRequest {
        use crate::distribution_release::{
            ModuleStaticDistributionReleaseInsert, advance_release_state_optional,
            insert_admission, insert_release, load_release_state,
        };
        let tx = db.begin().await.unwrap();
        let state = load_release_state(&tx, true).await.unwrap();
        let mut release = release_record_fixture(
            Uuid::new_v4(),
            ModuleStaticDistributionReleaseStatus::Admitted,
        );
        release.release_revision = state.revision + 1;
        release.composition_revision = release.release_revision;
        release.evidence.bundle_root_digest = digest(hash);
        insert_staging_test_build(&tx, &mut release, digest(hash)).await;
        insert_release(
            &tx,
            ModuleStaticDistributionReleaseInsert {
                distribution_release_id: release.distribution_release_id,
                predecessor_release_id: None, // not a serving authority
                release_revision: release.release_revision,
                actor_id: release.admitted_by,
                admitted_at: release.admitted_at,
                distribution_build_id: release.distribution_build_id,
                composition_revision: release.composition_revision,
                composition_digest: &release.composition_digest,
                evidence: &release.evidence,
            },
        )
        .await
        .unwrap();
        insert_admission(
            &tx,
            Uuid::new_v4(),
            release.distribution_release_id,
            &release.admission,
            release.verified_at,
        )
        .await
        .unwrap();
        advance_release_state_optional(
            &tx,
            state.revision,
            release.release_revision,
            state.active_release_id,
        )
        .await
        .unwrap();
        let rollout_state = super::load_rollout_state(&tx, true).await.unwrap();
        tx.commit().await.unwrap();
        ModuleStaticDistributionRolloutRequest {
            distribution_release_id: release.distribution_release_id,
            expected_release_state_revision: release.release_revision,
            expected_distribution_release_revision: release.release_revision,
            expected_rollout_state_revision: rollout_state.revision,
            policy_revision: "policy-1".into(),
            installer_preparation_digest: None,
            context: crate::distribution_bootstrap::tests::context(),
        }
    }

    #[tokio::test]
    async fn sqlite_rollout_authority_rechecked_after_resolution_and_before_commit() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::distribution_bootstrap::tests::setup_owner_schema(&db).await;
        let command = admitted_rollout_probe(&db, 'a').await;
        let auth = RolloutAuthorityProbe::default();
        let service = super::SeaOrmModuleStaticDistributionRolloutService::with_infrastructure(
            db.clone(),
            auth.clone(),
            RolloutProbeTopology(None),
            ControlPlaneInfrastructure::for_database(db.clone()),
        );
        for denial in [2, 3] {
            auth.deny_on(denial);
            assert!(matches!(
                service.request(command.clone()).await,
                Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
            ));
            assert!(service.state().await.unwrap().desired_id.is_none());
        }
        auth.deny_on(0);
        let receipt = service.request(command.clone()).await.unwrap();
        assert_eq!(receipt.rollout_revision, 1);
        auth.deny_on(2);
        assert!(matches!(
            service.request(command.clone()).await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        auth.deny_on(0);
        assert!(!service.request(command.clone()).await.unwrap().created);
        let mut changed = command.clone();
        changed.context.trace_id = "changed-trace".into();
        assert!(matches!(
            service.request(changed).await,
            Err(ModuleStaticDistributionRolloutError::IdempotencyConflict)
        ));
        let claim = ModuleStaticDistributionAssignmentClaimCommand {
            node_id: "fixture-node".into(),
            agent_id: "fixture-agent".into(),
        };
        auth.deny_on(2);
        assert!(matches!(
            service.claim_assignment(claim.clone()).await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        assert!(
            service.get(receipt.rollout_id).await.unwrap().assignments[0]
                .active_claim_id
                .is_none()
        );
        auth.deny_on(0);
        let work = service.claim_assignment(claim).await.unwrap().unwrap();
        assert_eq!(work.rollout.rollout_id, receipt.rollout_id);
        let heartbeat = ModuleStaticDistributionAssignmentHeartbeatCommand {
            claim_id: work.claim_id,
            agent_id: "fixture-agent".into(),
        };
        auth.deny_on(2);
        assert!(matches!(
            service.heartbeat_assignment(heartbeat).await,
            Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(_))
        ));
        assert_eq!(
            service.get(receipt.rollout_id).await.unwrap().assignments[0].claim_expires_at,
            Some(work.lease_expires_at)
        );
    }

    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_concurrent_rollout_request_replays_under_owner_fence() {
        use sea_orm::ConnectOptions;
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
        let admin = Database::connect(url.as_str()).await.unwrap();
        let schema = format!("rollout_request_{}", Uuid::new_v4().simple());
        admin
            .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let mut options = ConnectOptions::new(url);
        options.set_schema_search_path(&schema).max_connections(4);
        let db = Database::connect(options).await.unwrap();
        crate::distribution_bootstrap::tests::setup_owner_schema(&db).await;
        let command = admitted_rollout_probe(&db, 'a').await;
        let service = super::SeaOrmModuleStaticDistributionRolloutService::with_infrastructure(
            db.clone(),
            RolloutAuthorityProbe::default(),
            RolloutProbeTopology(Some(Arc::new(tokio::sync::Barrier::new(2)))),
            ControlPlaneInfrastructure::for_database(db.clone()),
        );
        let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            tokio::join!(
                service.request(command.clone()),
                service.request(command.clone())
            )
        })
        .await
        .unwrap();
        let (first, second) = (first.unwrap(), second.unwrap());
        assert_ne!(first.created, second.created);
        assert_eq!(first.rollout_id, second.rollout_id);
        assert_eq!(service.state().await.unwrap().revision, 1);
        db.close().await.unwrap();
        admin
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    fn digest(character: char) -> String {
        format!("sha256:{}", character.to_string().repeat(64))
    }
}
