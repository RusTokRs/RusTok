//! Narrow native agent projection of the durable rollout owner.

use async_trait::async_trait;
use sea_orm::DatabaseConnection;

use crate::ControlPlaneInfrastructure;

use super::{
    ClaimScope, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand,
    ModuleStaticDistributionAssignmentHeartbeatReceipt, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionAssignmentWorkItem,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutRequest,
    ModuleStaticNativeDrainClaimCommand, ModuleStaticNativeDrainWorkItem,
    ModuleStaticNativeIngressClaimCommand, ModuleStaticNativeIngressObservationCommand,
    ModuleStaticNativeIngressObservationReceipt, ModuleStaticNativeIngressWorkItem,
    ModuleStaticNativeLaunchClaimCommand, ModuleStaticNativeLaunchWorkItem,
    ModuleStaticNativePredecessorDrainCommand, ModuleStaticNativePredecessorDrainReceipt,
    ModuleStaticNativeRecoveryDrainWorkItem, ModuleStaticNativeRecoveryExit,
    ModuleStaticNativeServingLease, ModuleStaticNativeServingReadCommand,
    ModuleStaticNativeServingRenewCommand, SeaOrmModuleStaticDistributionRolloutService,
};

/// Narrow port for authenticated native node agents. Only the durable
/// rollout owner selects work and admits observations; agents cannot create
/// desired rollouts, choose topology, or request recovery through this port.
#[async_trait]
pub trait ModuleStaticDistributionAgentPort: Send + Sync {
    /// Only an authenticated native execution principal may retrieve a
    /// successor launch; this never issues the worker or traffic assignment.
    async fn claim_native_launch(
        &self,
        _command: ModuleStaticNativeLaunchClaimCommand,
    ) -> Result<Option<ModuleStaticNativeLaunchWorkItem>, ModuleStaticDistributionRolloutError>
    {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native successor dispatch is not configured".into(),
        ))
    }

    /// Recovery dispatches are never returned by the Update launch endpoint.
    async fn claim_native_recovery_launch(
        &self,
        _command: ModuleStaticNativeLaunchClaimCommand,
    ) -> Result<Option<ModuleStaticNativeLaunchWorkItem>, ModuleStaticDistributionRolloutError>
    {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery launch dispatch is not configured".into(),
        ))
    }

    /// An authenticated execution peer may retrieve only an exact, separately
    /// authorized ingress bridge. It gets no assignment or Active authority.
    async fn claim_native_ingress(
        &self,
        _command: ModuleStaticNativeIngressClaimCommand,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, ModuleStaticDistributionRolloutError>
    {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native ingress dispatch is not configured".into(),
        ))
    }

    /// Records a live bridge observation, not assignment readiness or activation.
    async fn record_native_ingress(
        &self,
        _command: ModuleStaticNativeIngressObservationCommand,
    ) -> Result<ModuleStaticNativeIngressObservationReceipt, ModuleStaticDistributionRolloutError>
    {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native ingress observation is not configured".into(),
        ))
    }

    async fn claim_native_recovery_ingress(
        &self,
        _command: ModuleStaticNativeIngressClaimCommand,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, ModuleStaticDistributionRolloutError>
    {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery ingress dispatch is not configured".into(),
        ))
    }

    /// Records a live bridge observation, not assignment readiness or activation.
    async fn record_native_recovery_ingress(
        &self,
        _command: ModuleStaticNativeIngressObservationCommand,
    ) -> Result<ModuleStaticNativeIngressObservationReceipt, ModuleStaticDistributionRolloutError>
    {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery ingress observation is not configured".into(),
        ))
    }

    async fn read_native_serving(
        &self,
        _command: ModuleStaticNativeServingReadCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native serving is not configured".into(),
        ))
    }

    async fn renew_native_serving(
        &self,
        _command: ModuleStaticNativeServingRenewCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native serving is not configured".into(),
        ))
    }

    /// Recovery has its own execution channel. No Update read or renewal
    /// may consume the retained process's lease.
    async fn read_native_recovery_serving(
        &self,
        _command: ModuleStaticNativeServingReadCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery serving is not configured".into(),
        ))
    }

    async fn renew_native_recovery_serving(
        &self,
        _command: ModuleStaticNativeServingRenewCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery serving is not configured".into(),
        ))
    }

    /// Only the drain-supervisor transport may dispatch an authorized stop.
    async fn claim_native_drain(
        &self,
        _command: ModuleStaticNativeDrainClaimCommand,
    ) -> Result<Option<ModuleStaticNativeDrainWorkItem>, ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native predecessor stop dispatch is not configured".into(),
        ))
    }

    /// Recovery is a separate opt-in for the exact serving executor. The
    /// Update-only transport and supervisors must not call this port.
    async fn claim_native_recovery_drain(
        &self,
        _command: ModuleStaticNativeDrainClaimCommand,
    ) -> Result<Option<ModuleStaticNativeRecoveryDrainWorkItem>, ModuleStaticDistributionRolloutError>
    {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native recovery stop dispatch is not configured".into(),
        ))
    }

    /// Only the exact serving executor can attest its Recovery exit.
    async fn record_attested_native_recovery_drain(
        &self,
        _exit: ModuleStaticNativeRecoveryExit,
        _node_id: String,
        _actor_id: uuid::Uuid,
    ) -> Result<ModuleStaticNativePredecessorDrainReceipt, ModuleStaticDistributionRolloutError>
    {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native Recovery exit recording is not configured".into(),
        ))
    }

    /// Only the authenticated drain-supervisor transport may call this port.
    async fn record_attested_native_predecessor_drain(
        &self,
        _command: ModuleStaticNativePredecessorDrainCommand,
    ) -> Result<ModuleStaticNativePredecessorDrainReceipt, ModuleStaticDistributionRolloutError>
    {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native predecessor drain is not configured".into(),
        ))
    }

    async fn claim_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    >;

    /// Claims only work that needs local byte preparation. The owner never
    /// gives this caller a lease on a ready-to-start or serving assignment.
    async fn claim_preparation(
        &self,
        command: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    >;

    async fn heartbeat_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<
        ModuleStaticDistributionAssignmentHeartbeatReceipt,
        ModuleStaticDistributionRolloutError,
    >;

    async fn report_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentReport,
    ) -> Result<ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionRolloutError>;
}

/// Owner projection for an independently authenticated transport process.
/// The inner type has no topology resolver and is not accessible to callers.
#[derive(Clone)]
pub struct SeaOrmModuleStaticDistributionAgentService {
    inner: SeaOrmModuleStaticDistributionRolloutService<AgentPortOnlyAuthorizer, ()>,
}

#[derive(Clone, Copy)]
struct AgentPortOnlyAuthorizer;

#[async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for AgentPortOnlyAuthorizer {
    async fn authorize_request(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _command: &ModuleStaticDistributionRolloutRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native node agents cannot request rollouts".into(),
        ))
    }

    async fn authorize_report(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _command: &ModuleStaticDistributionAssignmentReport,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Ok(())
    }

    async fn authorize_assignment_claim(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _command: &ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Ok(())
    }

    async fn authorize_assignment_heartbeat(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _command: &ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Ok(())
    }

    async fn authorize_recovery(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _command: &ModuleStaticDistributionRecoveryRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "native node agents cannot request rollout recovery".into(),
        ))
    }
}

impl SeaOrmModuleStaticDistributionAgentService {
    pub(crate) fn with_infrastructure(
        db: DatabaseConnection,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            inner: SeaOrmModuleStaticDistributionRolloutService {
                db,
                authorizer: AgentPortOnlyAuthorizer,
                topology: (),
                infrastructure,
            },
        }
    }
}

#[async_trait]
impl ModuleStaticDistributionAgentPort for SeaOrmModuleStaticDistributionAgentService {
    async fn claim_native_launch(
        &self,
        command: ModuleStaticNativeLaunchClaimCommand,
    ) -> Result<Option<ModuleStaticNativeLaunchWorkItem>, ModuleStaticDistributionRolloutError>
    {
        self.inner.claim_authenticated_native_launch(command).await
    }

    async fn claim_native_recovery_launch(
        &self,
        command: ModuleStaticNativeLaunchClaimCommand,
    ) -> Result<Option<ModuleStaticNativeLaunchWorkItem>, ModuleStaticDistributionRolloutError>
    {
        self.inner
            .claim_authenticated_native_recovery_launch(command)
            .await
    }

    async fn claim_native_ingress(
        &self,
        command: ModuleStaticNativeIngressClaimCommand,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, ModuleStaticDistributionRolloutError>
    {
        self.inner.claim_authenticated_native_ingress(command).await
    }

    async fn record_native_ingress(
        &self,
        command: ModuleStaticNativeIngressObservationCommand,
    ) -> Result<ModuleStaticNativeIngressObservationReceipt, ModuleStaticDistributionRolloutError>
    {
        self.inner
            .record_authenticated_native_ingress(command)
            .await
    }

    async fn claim_native_recovery_ingress(
        &self,
        command: ModuleStaticNativeIngressClaimCommand,
    ) -> Result<Option<ModuleStaticNativeIngressWorkItem>, ModuleStaticDistributionRolloutError>
    {
        self.inner
            .claim_authenticated_native_recovery_ingress(command)
            .await
    }

    async fn record_native_recovery_ingress(
        &self,
        command: ModuleStaticNativeIngressObservationCommand,
    ) -> Result<ModuleStaticNativeIngressObservationReceipt, ModuleStaticDistributionRolloutError>
    {
        self.inner
            .record_authenticated_native_recovery_ingress(command)
            .await
    }

    async fn read_native_serving(
        &self,
        command: ModuleStaticNativeServingReadCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.inner.read_authenticated_native_serving(command).await
    }

    async fn renew_native_serving(
        &self,
        command: ModuleStaticNativeServingRenewCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.inner.renew_authenticated_native_serving(command).await
    }

    async fn read_native_recovery_serving(
        &self,
        command: ModuleStaticNativeServingReadCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.inner
            .read_authenticated_native_recovery_serving(command)
            .await
    }

    async fn renew_native_recovery_serving(
        &self,
        command: ModuleStaticNativeServingRenewCommand,
    ) -> Result<ModuleStaticNativeServingLease, ModuleStaticDistributionRolloutError> {
        self.inner
            .renew_authenticated_native_recovery_serving(command)
            .await
    }

    async fn claim_native_drain(
        &self,
        command: ModuleStaticNativeDrainClaimCommand,
    ) -> Result<Option<ModuleStaticNativeDrainWorkItem>, ModuleStaticDistributionRolloutError> {
        self.inner.claim_authenticated_native_drain(command).await
    }

    async fn claim_native_recovery_drain(
        &self,
        command: ModuleStaticNativeDrainClaimCommand,
    ) -> Result<Option<ModuleStaticNativeRecoveryDrainWorkItem>, ModuleStaticDistributionRolloutError>
    {
        self.inner
            .claim_authenticated_native_recovery_drain(command)
            .await
    }

    async fn record_attested_native_recovery_drain(
        &self,
        exit: ModuleStaticNativeRecoveryExit,
        node_id: String,
        actor_id: uuid::Uuid,
    ) -> Result<ModuleStaticNativePredecessorDrainReceipt, ModuleStaticDistributionRolloutError>
    {
        self.inner
            .record_authenticated_native_recovery_drain(exit, node_id, actor_id)
            .await
    }

    async fn record_attested_native_predecessor_drain(
        &self,
        command: ModuleStaticNativePredecessorDrainCommand,
    ) -> Result<ModuleStaticNativePredecessorDrainReceipt, ModuleStaticDistributionRolloutError>
    {
        self.inner
            .record_authenticated_native_predecessor_drain(command)
            .await
    }

    async fn claim_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        self.inner.claim_in_scope(command, ClaimScope::Native).await
    }

    async fn claim_preparation(
        &self,
        command: ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<
        Option<ModuleStaticDistributionAssignmentWorkItem>,
        ModuleStaticDistributionRolloutError,
    > {
        self.inner
            .claim_in_scope(command, ClaimScope::Preparation)
            .await
    }

    async fn heartbeat_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<
        ModuleStaticDistributionAssignmentHeartbeatReceipt,
        ModuleStaticDistributionRolloutError,
    > {
        self.inner
            .heartbeat_in_scope(command, ClaimScope::Native)
            .await
    }

    async fn report_assignment(
        &self,
        command: ModuleStaticDistributionAssignmentReport,
    ) -> Result<ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionRolloutError>
    {
        self.inner
            .report_in_scope(command, ClaimScope::Native)
            .await
    }
}
