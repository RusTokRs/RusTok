//! Durable owner reconciliation for dynamic artifact and sandbox assignments.
//!
//! The module control plane selects a complete desired set. Authenticated node
//! agents can only claim and report their own exact assignment; the owner
//! persists every observed identity, fences stale lifecycle changes, and alone
//! advances the durable observed head.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, QueryResult, Statement};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;
use uuid::Uuid;

use rustok_events::DomainEvent;

use crate::backend::SupportedBackend;
use crate::{
    ArtifactPayloadKind, ControlPlaneInfrastructure, ModuleCommandContext,
    data::uuid_from_row,
    installation::{InstalledModuleArtifact, ModuleInstallationScope, valid_digest},
    promotion::{digest_json, valid_reference},
    reconciliation::{
        ModuleDesiredObservedState, ModuleReconciliationEvidence, ModuleReconciliationFailure,
        ModuleReconciliationPhase,
    },
};

const RECONCILIATION_STATE_ID: &str = "current";
const TOPOLOGY_DIGEST_CONTRACT: &str = "rustok.artifact_node_reconciliation.topology";
const MAX_TARGET_ASSIGNMENTS: usize = 1024;
const MAX_REFERENCE_BYTES: usize = 512;
const MAX_EXECUTOR_ABI_BYTES: usize = 128;
const MAX_PAYLOAD_MEDIA_TYPE_BYTES: usize = 256;
const MAX_AGENT_ID_BYTES: usize = 128;
const MAX_FAILURE_CODE_BYTES: usize = 128;
const MAX_FAILURE_DETAIL_BYTES: usize = 2_000;
/// Owner-issued node assignment leases are fixed at five minutes. Deployment
/// agents use this public contract to keep their bounded heartbeat interval
/// safely below the owner fence without reimplementing the value.
pub const MODULE_ARTIFACT_NODE_ASSIGNMENT_LEASE_SECONDS: i64 = 300;

/// The immutable scope class an agent needs to enforce its artifact boundary.
/// The tenant identity remains owner-local and is never included in a node
/// work item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleArtifactNodeInstallationScope {
    Platform,
    Tenant,
}

impl ModuleArtifactNodeInstallationScope {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Platform => "platform",
            Self::Tenant => "tenant",
        }
    }

    fn parse(value: &str) -> Result<Self, ModuleArtifactNodeReconciliationError> {
        match value {
            "platform" => Ok(Self::Platform),
            "tenant" => Ok(Self::Tenant),
            _ => Err(ModuleArtifactNodeReconciliationError::Store(
                "artifact node assignment installation scope is invalid".to_string(),
            )),
        }
    }
}

/// Aggregate lifecycle state. Only the owner moves an assignment from healthy
/// to active, and only a converged aggregate becomes the observed head.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleArtifactNodeReconciliationStatus {
    Preparing,
    Activating,
    Converged,
    Failed,
    Degraded,
    Superseded,
}

impl ModuleArtifactNodeReconciliationStatus {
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

    fn parse(value: &str) -> Result<Self, ModuleArtifactNodeReconciliationError> {
        match value {
            "preparing" => Ok(Self::Preparing),
            "activating" => Ok(Self::Activating),
            "converged" => Ok(Self::Converged),
            "failed" => Ok(Self::Failed),
            "degraded" => Ok(Self::Degraded),
            "superseded" => Ok(Self::Superseded),
            _ => Err(ModuleArtifactNodeReconciliationError::Store(
                "artifact node reconciliation status is invalid".to_string(),
            )),
        }
    }

    const fn is_claimable(self) -> bool {
        matches!(
            self,
            Self::Preparing | Self::Activating | Self::Converged | Self::Degraded
        )
    }
}

/// One owner-selected node/installation pair. The resolver deliberately
/// carries no release, capability, or artifact values: those are loaded from
/// the control-plane-owned admitted installation record inside the request
/// transaction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeAssignmentTarget {
    pub node_id: Uuid,
    pub installation_id: Uuid,
}

/// A deterministic owner topology snapshot. Its digest binds the reference and
/// sorted node/installation target set before persistent assignments are made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeTopologySnapshot {
    pub topology_reference: String,
    pub topology_digest: String,
    pub assignments: Vec<ModuleArtifactNodeAssignmentTarget>,
}

/// Trusted owner seam for topology selection. The resolver may use deployment
/// metadata, but it cannot inject artifact identity because the owner reloads
/// every installation under its own transaction and locks it before writing.
/// Failure of a [`ModuleArtifactNodeTopologyResolver`] port.
#[derive(Debug, Error)]
pub enum ModuleArtifactNodeTopologyResolveError {
    #[error("deployment topology resolution is not supported by this port")]
    Unsupported,
    #[error("policy revision changed during topology resolution")]
    PolicyRevisionChanged,
    #[error("{0}")]
    Store(String),
}

#[async_trait]
pub trait ModuleArtifactNodeTopologyResolver: Send + Sync {
    async fn resolve(
        &self,
        policy_revision: &str,
    ) -> Result<ModuleArtifactNodeTopologySnapshot, ModuleArtifactNodeTopologyResolveError>;
}

/// Requests a fresh desired set after a policy, topology, or admitted artifact
/// identity change. The expected state revision prevents two operators from
/// silently replacing each other's target set. `topology_digest` binds the
/// resolver output into the idempotency identity so a replay cannot substitute
/// another deployment target set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeReconciliationRequest {
    pub expected_reconciliation_state_revision: u64,
    /// Deployment intent revision, not a tenant serving-policy revision.
    /// The owner derives the assignment revision from this and frozen topology.
    pub policy_revision: String,
    pub topology_digest: String,
    pub context: ModuleCommandContext,
}

/// Authenticated pull request from one node agent. The authorizer binds the
/// agent principal to `node_id`; this command never selects an installation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeAssignmentClaimCommand {
    pub node_id: Uuid,
    pub agent_id: String,
}

/// Extends one exact assignment lease while materialization or health checking
/// is still in progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeAssignmentHeartbeatCommand {
    pub claim_id: Uuid,
    pub agent_id: String,
}

/// Complete immutable identity expected by an agent for one selected artifact.
/// Tenant identity, secret references, grants, and database access are not
/// exposed through this transport-neutral owner contract.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeAssignment {
    pub node_id: Uuid,
    pub installation_id: Uuid,
    pub installation_scope: ModuleArtifactNodeInstallationScope,
    pub release_digest: String,
    pub payload_digest: String,
    pub payload_kind: ArtifactPayloadKind,
    pub payload_media_type: String,
    pub admission_revision: u64,
    pub dependency_graph_revision: u64,
    pub dependency_graph_digest: String,
    pub capability_grant_revision: u64,
    pub executor_abi: String,
    pub policy_revision: String,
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

/// Immutable aggregate identity carried with every node work item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeReconciliationWorkIdentity {
    pub reconciliation_id: Uuid,
    pub reconciliation_revision: u64,
    pub topology_reference: String,
    pub topology_digest: String,
    pub policy_revision: String,
}

/// One owner-issued work lease. It intentionally contains one assignment only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeAssignmentWorkItem {
    pub claim_id: Uuid,
    /// Database clock sampled after final claim settlement under the owner locks.
    pub lease_issued_at: DateTime<Utc>,
    pub lease_expires_at: DateTime<Utc>,
    pub expected_observation_revision: u64,
    pub reconciliation: ModuleArtifactNodeReconciliationWorkIdentity,
    pub assignment: ModuleArtifactNodeAssignment,
    /// Immutable physical locator bound to this exact claim. None is the legacy digest layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_generation_id: Option<Uuid>,
}

impl ModuleArtifactNodeAssignmentWorkItem {
    pub fn remaining_window(&self) -> Option<std::time::Duration> {
        assignment_lease_window(self.lease_issued_at, self.lease_expires_at)
    }
}

/// A node report must echo the full owner-issued identity. This turns an agent
/// response into evidence for a particular admitted artifact rather than a
/// generic readiness signal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeAssignmentReport {
    pub claim_id: Uuid,
    pub reconciliation_id: Uuid,
    pub node_id: Uuid,
    pub installation_id: Uuid,
    pub expected_observation_revision: u64,
    pub phase: ModuleReconciliationPhase,
    pub installation_scope: ModuleArtifactNodeInstallationScope,
    pub release_digest: String,
    pub payload_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_generation_id: Option<Uuid>,
    pub payload_kind: ArtifactPayloadKind,
    pub payload_media_type: String,
    pub admission_revision: u64,
    pub dependency_graph_revision: u64,
    pub dependency_graph_digest: String,
    pub capability_grant_revision: u64,
    pub executor_abi: String,
    pub policy_revision: String,
    pub health_evidence: Option<ModuleReconciliationEvidence>,
    pub failure: Option<ModuleReconciliationFailure>,
    pub agent_id: String,
    pub idempotency_key: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeAssignmentHeartbeatReceipt {
    pub claim_id: Uuid,
    pub lease_issued_at: DateTime<Utc>,
    pub lease_expires_at: DateTime<Utc>,
}

impl ModuleArtifactNodeAssignmentHeartbeatReceipt {
    pub fn remaining_window(&self) -> Option<std::time::Duration> {
        assignment_lease_window(self.lease_issued_at, self.lease_expires_at)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeReconciliation {
    pub reconciliation_id: Uuid,
    pub predecessor_reconciliation_id: Option<Uuid>,
    pub reconciliation_revision: u64,
    pub topology_reference: String,
    pub topology_digest: String,
    pub policy_revision: String,
    pub target_assignment_count: u16,
    pub status: ModuleArtifactNodeReconciliationStatus,
    pub requested_by: Uuid,
    pub failure: Option<ModuleReconciliationFailure>,
    pub assignments: Vec<ModuleArtifactNodeAssignment>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeReconciliationReceipt {
    pub reconciliation_id: Uuid,
    pub reconciliation_revision: u64,
    pub reconciliation_state_revision: u64,
    pub status: ModuleArtifactNodeReconciliationStatus,
    pub created: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleArtifactNodeAssignmentReportReceipt {
    pub reconciliation_id: Uuid,
    pub reconciliation_revision: u64,
    pub reconciliation_state_revision: u64,
    pub reconciliation_status: ModuleArtifactNodeReconciliationStatus,
    pub node_id: Uuid,
    pub installation_id: Uuid,
    pub observation_revision: u64,
    pub phase: ModuleReconciliationPhase,
    pub created: bool,
}

/// The authorizer observes or retains current authority on the same owner
/// transaction, before owner locks and again before successful settlement.
/// Topology resolution never runs while holding that transaction.
#[async_trait]
pub trait ModuleArtifactNodeReconciliationAuthorizer: Send + Sync {
    async fn authorize_request(
        &self,
        transaction: &DatabaseTransaction,
        command: &ModuleArtifactNodeReconciliationRequest,
    ) -> Result<(), ModuleArtifactNodeReconciliationError>;

    async fn authorize_assignment_claim(
        &self,
        transaction: &DatabaseTransaction,
        command: &ModuleArtifactNodeAssignmentClaimCommand,
    ) -> Result<(), ModuleArtifactNodeReconciliationError>;

    async fn authorize_assignment_heartbeat(
        &self,
        transaction: &DatabaseTransaction,
        command: &ModuleArtifactNodeAssignmentHeartbeatCommand,
    ) -> Result<(), ModuleArtifactNodeReconciliationError>;

    async fn authorize_report(
        &self,
        transaction: &DatabaseTransaction,
        command: &ModuleArtifactNodeAssignmentReport,
    ) -> Result<(), ModuleArtifactNodeReconciliationError>;
}

/// Narrow authenticated node-agent boundary over the owner reconciliation
/// aggregate. Transport adapters authenticate a deployment principal before
/// constructing these commands; the port never accepts topology or artifact
/// selection from an agent.
#[async_trait]
pub trait ModuleArtifactNodeAgentPort: Send + Sync {
    async fn claim_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentClaimCommand,
    ) -> Result<Option<ModuleArtifactNodeAssignmentWorkItem>, ModuleArtifactNodeReconciliationError>;

    async fn heartbeat_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentHeartbeatCommand,
    ) -> Result<ModuleArtifactNodeAssignmentHeartbeatReceipt, ModuleArtifactNodeReconciliationError>;

    async fn report_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentReport,
    ) -> Result<ModuleArtifactNodeAssignmentReportReceipt, ModuleArtifactNodeReconciliationError>;
}

/// SeaORM implementation of the dynamic artifact/sandbox node-reconciliation
/// owner. It is deliberately independent of `rustok-sandbox` and deployment
/// transports: those components call this owner through authenticated adapters.
#[derive(Clone)]
pub struct SeaOrmModuleArtifactNodeReconciliationService<A, T> {
    db: DatabaseConnection,
    authorizer: A,
    topology: T,
    infrastructure: ControlPlaneInfrastructure,
}

/// Owner-only projection of the authenticated node-agent port. It deliberately
/// exposes no desired-topology request, state projection, or reconciliation
/// lookup. Deployment transports authenticate the node principal before they
/// call this projection; the durable owner remains the sole authority for
/// claims, lease renewal, and observed assignment reports.
#[derive(Clone)]
pub struct SeaOrmModuleArtifactNodeAgentService {
    inner: SeaOrmModuleArtifactNodeReconciliationService<
        AgentPortOnlyAuthorizer,
        AgentPortOnlyTopologyResolver,
    >,
}

#[derive(Clone, Copy)]
struct AgentPortOnlyAuthorizer;

#[derive(Clone, Copy)]
struct AgentPortOnlyTopologyResolver;

#[async_trait]
impl ModuleArtifactNodeReconciliationAuthorizer for AgentPortOnlyAuthorizer {
    async fn authorize_request(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleArtifactNodeReconciliationRequest,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        Err(ModuleArtifactNodeReconciliationError::AuthorizationDenied(
            "the artifact node agent port cannot request desired topology".to_string(),
        ))
    }

    async fn authorize_assignment_claim(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleArtifactNodeAssignmentClaimCommand,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        Ok(())
    }

    async fn authorize_assignment_heartbeat(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleArtifactNodeAssignmentHeartbeatCommand,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        Ok(())
    }

    async fn authorize_report(
        &self,
        _transaction: &DatabaseTransaction,
        _command: &ModuleArtifactNodeAssignmentReport,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        Ok(())
    }
}

#[async_trait]
impl ModuleArtifactNodeTopologyResolver for AgentPortOnlyTopologyResolver {
    async fn resolve(
        &self,
        _policy_revision: &str,
    ) -> Result<ModuleArtifactNodeTopologySnapshot, ModuleArtifactNodeTopologyResolveError> {
        Err(ModuleArtifactNodeTopologyResolveError::Unsupported)
    }
}

impl SeaOrmModuleArtifactNodeAgentService {
    pub(crate) fn with_infrastructure(
        db: DatabaseConnection,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            inner: SeaOrmModuleArtifactNodeReconciliationService::with_infrastructure(
                db,
                AgentPortOnlyAuthorizer,
                AgentPortOnlyTopologyResolver,
                infrastructure,
            ),
        }
    }
}

/// Read-only execution gate for one server node. It proves that the exact
/// installation selected by the runtime still belongs to the durable observed
/// reconciliation head; neither a node-local cache nor a worker readiness
/// response can substitute for that proof.
#[derive(Clone)]
pub struct SeaOrmArtifactNodeReadiness {
    db: DatabaseConnection,
    node_id: Uuid,
}

impl SeaOrmArtifactNodeReadiness {
    pub fn new(
        db: DatabaseConnection,
        node_id: Uuid,
    ) -> Result<Self, ModuleArtifactNodeReconciliationError> {
        if node_id.is_nil() {
            return Err(ModuleArtifactNodeReconciliationError::InvalidNodeIdentity);
        }
        Ok(Self { db, node_id })
    }

    /// Require the root and every artifact in its effective dependency and
    /// co-requisite closure on this node. A single observed-head revision must
    /// span all checks; a concurrent reconciliation forces a fresh admission.
    /// Neither a compatible version nor a ready root substitutes for an exact
    /// dependency lock identity. Static dependencies have no artifact digest
    /// proof and cannot satisfy an artifact lock node.
    pub async fn require_active_policy_closure(
        &self,
        tenant_id: Uuid,
        artifact: &InstalledModuleArtifact,
        policy: &crate::ModuleEffectivePolicy,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        self.capture_active_policy_closure(tenant_id, artifact, policy)
            .await
            .map(|_| ())
    }

    /// Capture the same exact serving closure that passed readiness admission.
    /// This is owner-issued host evidence, not a guest token or a durable grant.
    pub async fn capture_active_policy_closure(
        &self,
        tenant_id: Uuid,
        artifact: &InstalledModuleArtifact,
        policy: &crate::ModuleEffectivePolicy,
    ) -> Result<ArtifactServingClosure, ModuleArtifactNodeReconciliationError> {
        let before = load_state(&self.db, false).await?;
        before
            .converged_id()
            .ok_or(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)?;
        let selected = crate::SeaOrmArtifactInstallationStore::new(self.db.clone())
            .list_active_for_tenant(tenant_id)
            .await
            .map_err(store_error)?;
        let selected = selected
            .into_iter()
            .map(|item| (item.release.slug.clone(), item))
            .collect::<BTreeMap<_, _>>();
        let mut closure = ArtifactServingClosure::from_policy_selection(
            &self.db, tenant_id, artifact, policy, &selected,
        )
        .await?;
        let members = closure
            .artifacts
            .values()
            .map(|(item, _)| Ok((item.installation_id, runtime_installation_identity(item)?)))
            .collect::<Result<Vec<_>, ModuleArtifactNodeReconciliationError>>()?;
        // Digest, head and observations must come from one consistent
        // owner snapshot. Do not attach a newer deployment to an older read.
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_tenant_scope(&tx, tenant_id)
            .await
            .map_err(store_error)?;
        let readiness = ServingDeploymentReadiness::capture_on(&tx, self.node_id, &members).await?;
        if readiness.state != before {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
        tx.commit().await.map_err(store_error)?;
        if load_state(&self.db, false).await? != before {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
        closure.readiness = Some(readiness);
        Ok(closure)
    }

    /// Requires the complete durable assignment identity and current owner
    /// deployment readiness revision for the admitted installation selected by
    /// the runtime. Use require_active_policy_closure for serving authority. The method deliberately does not accept a slug, release tag,
    /// cache generation, or agent report.
    pub async fn require_active(
        &self,
        artifact: &InstalledModuleArtifact,
        policy_revision: &str,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        let identity = runtime_installation_identity(artifact)?;
        self.require_active_identity(artifact.installation_id, &identity, policy_revision)
            .await
    }

    async fn require_active_identity(
        &self,
        installation_id: Uuid,
        identity: &InstallationIdentity,
        policy_revision: &str,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        require_active_identity_on(
            &self.db,
            self.node_id,
            installation_id,
            identity,
            policy_revision,
        )
        .await
        .map(|_| ())
    }
}

fn runtime_installation_identity(
    artifact: &InstalledModuleArtifact,
) -> Result<InstallationIdentity, ModuleArtifactNodeReconciliationError> {
    let identity = InstallationIdentity {
        installation_scope: match artifact.scope {
            ModuleInstallationScope::Platform => ModuleArtifactNodeInstallationScope::Platform,
            ModuleInstallationScope::Tenant { .. } => ModuleArtifactNodeInstallationScope::Tenant,
        },
        release_digest: artifact.reference.digest.clone(),
        payload_digest: artifact.descriptor.artifact_digest.clone(),
        payload_kind: artifact.descriptor.payload_kind,
        payload_media_type: artifact.payload_media_type.clone(),
        admission_revision: 0,
        dependency_graph_revision: artifact.dependency_lock.graph_revision,
        dependency_graph_digest: artifact.dependency_lock.graph_digest.clone(),
        capability_grant_revision: artifact.capability_grant_revision,
        executor_abi: artifact.descriptor.runtime_abi.clone(),
    };
    if artifact.installation_id.is_nil()
        || !valid_digest(&identity.release_digest)
        || !valid_digest(&identity.payload_digest)
        || !valid_text(&identity.payload_media_type, MAX_PAYLOAD_MEDIA_TYPE_BYTES)
        || identity.dependency_graph_revision == 0
        || !valid_digest(&identity.dependency_graph_digest)
        || identity.capability_grant_revision == 0
        || !valid_text(&identity.executor_abi, MAX_EXECUTOR_ABI_BYTES)
    {
        return Err(ModuleArtifactNodeReconciliationError::InvalidRuntimeIdentity);
    }
    Ok(identity)
}

async fn require_active_identity_on(
    connection: &impl ConnectionTrait,
    node_id: Uuid,
    installation_id: Uuid,
    identity: &InstallationIdentity,
    policy_revision: &str,
) -> Result<u64, ModuleArtifactNodeReconciliationError> {
    if node_id.is_nil() || installation_id.is_nil() || !valid_digest(policy_revision) {
        return Err(ModuleArtifactNodeReconciliationError::InvalidRuntimeIdentity);
    }
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT assignment.observation_revision \
                 FROM module_artifact_node_reconciliation_state state \
                 JOIN module_artifact_node_reconciliations reconciliation \
                   ON reconciliation.reconciliation_id = state.observed_reconciliation_id \
                 JOIN module_artifact_node_reconciliation_assignments assignment \
                   ON assignment.reconciliation_id = reconciliation.reconciliation_id \
                 JOIN module_artifact_installations installation \
                   ON installation.installation_id = assignment.installation_id \
                 JOIN module_artifact_admissions admission \
                   ON admission.installation_id = installation.installation_id \
                 WHERE state.state_id = {} \
                   AND reconciliation.status = 'converged' \
                   AND state.desired_reconciliation_id = state.observed_reconciliation_id \
                   AND reconciliation.deployment_intent_revision IS NOT NULL \
                   AND reconciliation.policy_revision = {} \
                   AND assignment.node_id = {} \
                   AND assignment.installation_id = {} \
                   AND assignment.phase = 'active' \
                   AND assignment.installation_scope = {} \
                   AND assignment.release_digest = {} \
                   AND assignment.payload_digest = {} \
                   AND assignment.payload_kind = {} \
                   AND assignment.payload_media_type = {} \
                   AND assignment.dependency_graph_revision = {} \
                   AND assignment.dependency_graph_digest = {} \
                   AND assignment.capability_grant_revision = {} \
                   AND assignment.executor_abi = {} \
                   AND assignment.policy_revision = reconciliation.policy_revision \
                   AND assignment.observed_installation_scope = assignment.installation_scope \
                   AND assignment.observed_release_digest = assignment.release_digest \
                   AND assignment.observed_payload_digest = assignment.payload_digest \
                   AND assignment.observed_payload_kind = assignment.payload_kind \
                   AND assignment.observed_payload_media_type = assignment.payload_media_type \
                   AND assignment.observed_admission_revision = assignment.admission_revision \
                   AND assignment.observed_dependency_graph_revision = assignment.dependency_graph_revision \
                   AND assignment.observed_dependency_graph_digest = assignment.dependency_graph_digest \
                   AND assignment.observed_capability_grant_revision = assignment.capability_grant_revision \
                   AND assignment.observed_executor_abi = assignment.executor_abi \
                   AND assignment.observed_policy_revision = assignment.policy_revision \
                   AND installation.scope_kind = assignment.installation_scope \
                   AND installation.manifest_digest = assignment.release_digest \
                   AND installation.payload_digest = assignment.payload_digest \
                   AND installation.payload_kind = assignment.payload_kind \
                   AND installation.dependency_graph_revision = assignment.dependency_graph_revision \
                   AND installation.dependency_graph_digest = assignment.dependency_graph_digest \
                   AND installation.capability_grant_revision = assignment.capability_grant_revision \
                   AND installation.runtime_abi = assignment.executor_abi \
                   AND admission.revision = assignment.admission_revision \
                   AND admission.media_type = assignment.payload_media_type \
                   AND admission.status = 'active' \
                   AND NOT EXISTS ( \
                       SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                       WHERE uninstall.installation_id = installation.installation_id \
                   ) \
                 LIMIT 1",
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
            ),
            vec![
                RECONCILIATION_STATE_ID.into(),
                policy_revision.to_string().into(),
                backend.uuid_value(node_id),
                backend.uuid_value(installation_id),
                identity.installation_scope.as_str().into(),
                identity.release_digest.clone().into(),
                identity.payload_digest.clone().into(),
                identity.payload_kind.as_str().into(),
                identity.payload_media_type.clone().into(),
                revision_value(identity.dependency_graph_revision)?,
                identity.dependency_graph_digest.clone().into(),
                revision_value(identity.capability_grant_revision)?,
                identity.executor_abi.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    let row = row.ok_or(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)?;
    revision_from_row(&row, "observation_revision", false)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ServingDeploymentReadiness {
    state: ModuleDesiredObservedState,
    node_id: Uuid,
    deployment_revision: String,
    members: BTreeMap<Uuid, (InstallationIdentity, u64)>,
}

impl ServingDeploymentReadiness {
    async fn capture_on(
        tx: &DatabaseTransaction,
        node_id: Uuid,
        required: &[(Uuid, InstallationIdentity)],
    ) -> Result<Self, ModuleArtifactNodeReconciliationError> {
        let state = load_state(tx, false).await?;
        let head = state
            .converged_id()
            .ok_or(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)?;
        let deployment_revision = load_deployment_readiness_revision(tx, head).await?;
        let mut members = BTreeMap::new();
        for (id, identity) in required {
            let observation =
                require_active_identity_on(tx, node_id, *id, identity, &deployment_revision)
                    .await?;
            if members
                .insert(*id, (identity.clone(), observation))
                .is_some()
            {
                return Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable);
            }
        }
        if members.is_empty() {
            return Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable);
        }
        Ok(Self {
            state,
            node_id,
            deployment_revision,
            members,
        })
    }

    /// The selection closure already holds its slug fences (and SQLite
    /// write reservation). Every ledger writer holds the state row
    /// exclusively before touching reconciliation/assignment evidence.
    async fn require_current_on(
        &self,
        tx: &DatabaseTransaction,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        let current = load_state_with_lock(tx, StateLock::Shared).await?;
        if current != self.state {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
        let head = current
            .converged_id()
            .ok_or(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)?;
        if load_deployment_readiness_revision(tx, head).await? != self.deployment_revision {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
        for (id, (identity, expected_observation)) in &self.members {
            let current_observation = require_active_identity_on(
                tx,
                self.node_id,
                *id,
                identity,
                &self.deployment_revision,
            )
            .await?;
            if current_observation != *expected_observation {
                return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
            }
        }
        Ok(())
    }
}

/// Exact artifact members, security revisions and tenant lifecycle/override
/// evidence for every visited module (including native dependencies).
/// Private fields prevent constructing authority from guest input.
/// Platform composition changes are a separate owner boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactServingClosure {
    tenant_id: Uuid,
    artifacts: BTreeMap<String, (InstalledModuleArtifact, u64)>,
    generations: BTreeMap<String, crate::ArtifactSelectionGeneration>,
    registry_authorities: BTreeMap<String, crate::ArtifactRegistryExecutionAuthority>,
    tenant_intents: BTreeMap<String, ServingTenantIntent>,
    readiness: Option<ServingDeploymentReadiness>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ServingTenantIntent {
    lifecycle_revision: u64,
    override_intent: ServingOverrideIntent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ServingOverrideIntent {
    IgnoredCore,
    Exact(Option<bool>),
}

impl ServingOverrideIntent {
    fn from_policy_facts(
        facts: &[crate::ModuleEffectivePolicyFact],
    ) -> Result<Self, ModuleArtifactNodeReconciliationError> {
        use crate::{ModuleDefinitionKind, ModuleEffectivePolicyFact as Fact};
        let denied = || ModuleArtifactNodeReconciliationError::AssignmentUnavailable;
        let mut kind = None;
        let mut recorded = None;
        for fact in facts {
            match fact {
                Fact::Definition { module_kind, .. } => {
                    if kind.replace(module_kind).is_some() {
                        return Err(denied());
                    }
                }
                Fact::TenantOverride { enabled } if recorded.replace(*enabled).is_some() => {
                    return Err(denied());
                }
                _ => {}
            }
        }
        match kind.ok_or_else(denied)? {
            ModuleDefinitionKind::Core if recorded.is_none() => Ok(Self::IgnoredCore),
            ModuleDefinitionKind::Core => Err(denied()),
            ModuleDefinitionKind::Optional => Ok(Self::Exact(recorded)),
        }
    }

    async fn require_current_on(
        &self,
        tx: &DatabaseTransaction,
        tenant_id: Uuid,
        slug: &str,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        if let Self::Exact(expected) = self {
            let current = crate::recovery::read_tenant_override_enabled(tx, tenant_id, slug)
                .await
                .map_err(store_error)?;
            if &current != expected {
                return Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable);
            }
        }
        Ok(())
    }
}

impl ArtifactServingClosure {
    pub(crate) async fn from_policy_selection(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        root: &InstalledModuleArtifact,
        policy: &crate::ModuleEffectivePolicy,
        selected: &BTreeMap<String, InstalledModuleArtifact>,
    ) -> Result<Self, ModuleArtifactNodeReconciliationError> {
        let (required, visited) = serving_artifact_closure(tenant_id, root, policy, selected)?;
        let mut artifacts = BTreeMap::new();
        for item in required {
            let decision = policy
                .get_decision(&item.release.slug)
                .ok_or(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)?;
            let (revision, _) = clear_security_evidence(&decision.facts)?;
            artifacts.insert(item.release.slug.clone(), (item.clone(), revision));
        }
        // Read selection and its generations in one owner snapshot. If
        // selection changed since policy/readiness projection, fail closed.
        let tx = crate::backend::begin_snapshot_transaction(db)
            .await
            .map_err(store_error)?;
        crate::backend::set_tenant_scope(&tx, tenant_id)
            .await
            .map_err(store_error)?;
        let releases = artifacts
            .values()
            .map(|(item, _)| item.release.clone())
            .collect::<Vec<_>>();
        let current =
            crate::installation::resolve_active_many_in_transaction(&tx, &releases, tenant_id)
                .await
                .map_err(store_error)?;
        if current.len() != artifacts.len() {
            return Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable);
        }
        let mut generations = BTreeMap::new();
        let mut registry_authorities = BTreeMap::new();
        for ((slug, (expected, _)), actual) in artifacts.iter().zip(current) {
            if actual.map_err(store_error)? != *expected {
                return Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable);
            }
            let generation = crate::ArtifactSelectionGeneration::load_on(&tx, tenant_id, slug)
                .await
                .map_err(store_error)?;
            generations.insert(slug.clone(), generation);
            let decision = policy
                .get_decision(slug)
                .ok_or(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)?;
            let (_, status) = clear_security_evidence(&decision.facts)?;
            let authority =
                crate::ArtifactRegistryExecutionAuthority::load_on(&tx, &expected.release)
                    .await
                    .map_err(store_error)?;
            if authority.status() != status {
                return Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable);
            }
            registry_authorities.insert(slug.clone(), authority);
        }
        let mut tenant_intents = BTreeMap::new();
        for slug in visited {
            let decision = policy
                .get_decision(&slug)
                .ok_or(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)?;
            let override_intent = ServingOverrideIntent::from_policy_facts(&decision.facts)?;
            override_intent
                .require_current_on(&tx, tenant_id, &slug)
                .await?;
            let lifecycle = crate::StaticTenantLifecycleStore::snapshot(&tx, tenant_id, &slug)
                .await
                .map_err(store_error)?;
            tenant_intents.insert(
                slug,
                ServingTenantIntent {
                    lifecycle_revision: lifecycle.revision,
                    override_intent,
                },
            );
        }
        tx.commit().await.map_err(store_error)?;
        Ok(Self {
            tenant_id,
            artifacts,
            generations,
            registry_authorities,
            tenant_intents,
            readiness: None,
        })
    }

    pub fn root_security_revision(&self, root: &InstalledModuleArtifact) -> Option<u64> {
        self.artifacts
            .get(&root.release.slug)
            .filter(|(item, _)| item == root)
            .map(|(_, revision)| *revision)
    }

    pub fn root_registry_authority(
        &self,
        root: &InstalledModuleArtifact,
    ) -> Option<&crate::ArtifactRegistryExecutionAuthority> {
        self.artifacts
            .get(&root.release.slug)
            .filter(|(item, _)| item == root)?;
        self.registry_authorities.get(&root.release.slug)
    }

    /// Acquire all selection fences in slug order (platform then tenant for
    /// each slug), before reading any member. The caller retains the locks
    /// through commit. No pool checkout or guest code may run under them.
    pub async fn require_current_on(
        &self,
        tx: &DatabaseTransaction,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        let readiness = self
            .readiness
            .as_ref()
            .ok_or(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)?;
        self.require_selection_current_on(tx).await?;
        readiness.require_current_on(tx).await
    }

    /// Selection-only primitive; internal closure construction and regression
    /// fixtures cannot be mistaken for a readiness-authorized serving lease.
    pub(crate) async fn require_selection_current_on(
        &self,
        tx: &DatabaseTransaction,
    ) -> Result<(), ModuleArtifactNodeReconciliationError> {
        use crate::installation::{
            acquire_artifact_activation_lock, resolve_active_many_in_transaction,
            resolve_sandbox_policy_on,
        };
        let denied = || ModuleArtifactNodeReconciliationError::AssignmentUnavailable;
        if self.tenant_id.is_nil() || self.artifacts.is_empty() {
            return Err(denied());
        }
        crate::backend::set_tenant_scope(tx, self.tenant_id)
            .await
            .map_err(store_error)?;
        // All visited slugs share the platform lock with native/artifact
        // override writers, even when neither aggregate nor override exists.
        // Keep the same ordering for mixed native/artifact closures.
        for slug in self.tenant_intents.keys() {
            acquire_artifact_activation_lock(tx, &ModuleInstallationScope::Platform, slug)
                .await
                .map_err(store_error)?;
            if self.artifacts.contains_key(slug) {
                acquire_artifact_activation_lock(
                    tx,
                    &ModuleInstallationScope::Tenant {
                        tenant_id: self.tenant_id,
                    },
                    slug,
                )
                .await
                .map_err(store_error)?;
            }
        }
        for (slug, intent) in &self.tenant_intents {
            let current = crate::StaticTenantLifecycleStore::snapshot(tx, self.tenant_id, slug)
                .await
                .map_err(store_error)?;
            if current.revision != intent.lifecycle_revision {
                return Err(denied());
            }
            intent
                .override_intent
                .require_current_on(tx, self.tenant_id, slug)
                .await?;
        }
        if self.generations.len() != self.artifacts.len()
            || self.registry_authorities.len() != self.artifacts.len()
            || self
                .artifacts
                .keys()
                .any(|slug| !self.tenant_intents.contains_key(slug))
        {
            return Err(denied());
        }
        for slug in self.artifacts.keys() {
            self.generations
                .get(slug)
                .ok_or_else(denied)?
                .require_locked_on(tx)
                .await
                .map_err(store_error)?;
            self.registry_authorities
                .get(slug)
                .ok_or_else(denied)?
                .require_current_on(tx)
                .await
                .map_err(store_error)?;
        }
        let releases = self
            .artifacts
            .values()
            .map(|(item, _)| item.release.clone())
            .collect::<Vec<_>>();
        let current = resolve_active_many_in_transaction(tx, &releases, self.tenant_id)
            .await
            .map_err(store_error)?;
        if current.len() != self.artifacts.len() {
            return Err(denied());
        }
        for ((expected, revision), actual) in self.artifacts.values().zip(current) {
            let actual = actual.map_err(store_error)?;
            if &actual != expected {
                return Err(denied());
            }
            // A matching installation revision alone cannot prove that its
            // durable policy is still present and decodable.
            resolve_sandbox_policy_on(tx, &actual, self.tenant_id)
                .await
                .map_err(store_error)?;
            crate::SeaOrmModuleArtifactSecurityResolver::require_execution_revision_on(
                tx,
                &actual.release,
                *revision,
            )
            .await
            .map_err(store_error)?;
        }
        Ok(())
    }
}

fn clear_security_evidence(
    facts: &[crate::ModuleEffectivePolicyFact],
) -> Result<(u64, crate::ModuleArtifactRegistryReleaseStatus), ModuleArtifactNodeReconciliationError>
{
    use crate::{
        ModuleArtifactRegistryReleaseStatus, ModuleArtifactSecurityStatus,
        ModuleEffectivePolicyFact,
    };
    let denied = || ModuleArtifactNodeReconciliationError::AssignmentUnavailable;
    let mut security = None;
    let mut registry = None;
    for fact in facts {
        match fact {
            ModuleEffectivePolicyFact::ArtifactSecurity {
                revision, status, ..
            } => {
                if *status != ModuleArtifactSecurityStatus::Clear
                    || security.replace(*revision).is_some()
                {
                    return Err(denied());
                }
            }
            ModuleEffectivePolicyFact::RegistryRelease { status }
                if *status == ModuleArtifactRegistryReleaseStatus::Unavailable
                    || registry.replace(*status).is_some() =>
            {
                return Err(denied());
            }
            _ => {}
        }
    }
    Ok((security.ok_or_else(denied)?, registry.ok_or_else(denied)?))
}

/// Pure closure validation. Every selected artifact must still match the
/// policy's exact installation and durable runtime evidence, not just its slug.
pub(crate) fn serving_artifact_closure<'a>(
    tenant_id: Uuid,
    root: &InstalledModuleArtifact,
    policy: &crate::ModuleEffectivePolicy,
    selected: &'a BTreeMap<String, InstalledModuleArtifact>,
) -> Result<
    (Vec<&'a InstalledModuleArtifact>, BTreeSet<String>),
    ModuleArtifactNodeReconciliationError,
> {
    use crate::{ArtifactInstallationTarget, ModuleDefinitionSource, ModuleEffectivePolicyFact};
    let denied = || ModuleArtifactNodeReconciliationError::AssignmentUnavailable;
    if selected.get(&root.release.slug) != Some(root) {
        return Err(denied());
    }
    let mut pending = vec![root.release.slug.clone()];
    let mut visited = BTreeSet::new();
    let mut required = Vec::new();
    while let Some(slug) = pending.pop() {
        if !visited.insert(slug.clone()) {
            continue;
        }
        let decision = policy.get_decision(&slug).ok_or_else(denied)?;
        if !decision.enabled || !decision.denial_reasons.is_empty() {
            return Err(denied());
        }
        let mut definitions = decision.facts.iter().filter_map(|fact| match fact {
            ModuleEffectivePolicyFact::Definition { source, .. } => Some(source),
            _ => None,
        });
        let source = definitions.next().ok_or_else(denied)?;
        if definitions.next().is_some() {
            return Err(denied());
        }
        if let ModuleDefinitionSource::Artifact { release } = source {
            let item = selected.get(&slug).ok_or_else(denied)?;
            if &item.release != release
                || policy
                    .admit_artifact_execution(
                        tenant_id,
                        release,
                        ArtifactInstallationTarget::ExactInstallation {
                            installation_id: item.installation_id,
                        },
                    )
                    .is_none()
            {
                return Err(denied());
            }
            let exact_fact = decision.facts.iter().any(|fact| {
                matches!(fact,
                    ModuleEffectivePolicyFact::ArtifactInstallation {
                        installation_id, scope, release_digest, dependency_graph_revision,
                        dependency_graph_digest, capability_grant_revision,
                    } if *installation_id == item.installation_id && scope == &item.scope
                        && release_digest == &item.release.digest
                        && *dependency_graph_revision == item.dependency_lock.graph_revision
                        && dependency_graph_digest == &item.dependency_lock.graph_digest
                        && *capability_grant_revision == item.capability_grant_revision
                )
            });
            if !exact_fact {
                return Err(denied());
            }
            item.validate_dependency_lock().map_err(|_| denied())?;
            for lock in &item.dependency_lock.nodes {
                let dependency = selected.get(&lock.slug).ok_or_else(denied)?;
                if dependency.release.version != lock.version
                    || dependency.release.digest != lock.payload_digest
                    || dependency.reference.digest != lock.manifest_digest
                {
                    return Err(denied());
                }
                let actual_edges = dependency
                    .descriptor
                    .dependencies
                    .iter()
                    .map(|edge| edge.slug.as_str())
                    .collect::<BTreeSet<_>>();
                let locked_edges = lock
                    .dependencies
                    .iter()
                    .map(String::as_str)
                    .collect::<BTreeSet<_>>();
                if actual_edges != locked_edges {
                    return Err(denied());
                }
                pending.push(lock.slug.clone());
            }
            required.push(item);
        }
        for fact in &decision.facts {
            match fact {
                ModuleEffectivePolicyFact::Dependency {
                    module_slug,
                    enabled,
                } if *enabled => pending.push(module_slug.clone()),
                ModuleEffectivePolicyFact::CoRequisite {
                    module_slug,
                    enabled,
                    compatible,
                    ..
                } if *enabled && *compatible => pending.push(module_slug.clone()),
                ModuleEffectivePolicyFact::Dependency { .. }
                | ModuleEffectivePolicyFact::CoRequisite { .. } => return Err(denied()),
                _ => {}
            }
        }
    }
    // Stable order is useful for diagnostics and deterministic read behavior.
    required.sort_by_key(|item| item.installation_id);
    Ok((required, visited))
}

impl<A, T> SeaOrmModuleArtifactNodeReconciliationService<A, T>
where
    A: ModuleArtifactNodeReconciliationAuthorizer,
    T: ModuleArtifactNodeTopologyResolver,
{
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

    /// Persists a complete owner-selected desired assignment set and its
    /// transactional outbox event. Artifact metadata is read again under the
    /// transaction lock so a lifecycle change cannot race the desired record.
    pub async fn request(
        &self,
        command: ModuleArtifactNodeReconciliationRequest,
    ) -> Result<ModuleArtifactNodeReconciliationReceipt, ModuleArtifactNodeReconciliationError>
    {
        validate_request(&command)?;
        let preflight = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&preflight)
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_request(&preflight, &command)
            .await?;
        let request_digest =
            crate::idempotency::semantic_request_digest(&command).map_err(digest_error)?;
        let principal_id = command.context.actor_id.to_string();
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
            self.authorizer
                .authorize_request(&preflight, &command)
                .await?;
            preflight.commit().await.map_err(store_error)?;
            return replay_request(&operation);
        }
        preflight.commit().await.map_err(store_error)?;

        let topology = self
            .topology
            .resolve(&command.policy_revision)
            .await
            .map_err(ModuleArtifactNodeReconciliationError::TopologyResolution)?;
        validate_topology(&topology)?;
        if topology.topology_digest != command.topology_digest {
            return Err(ModuleArtifactNodeReconciliationError::TopologyDigestMismatch);
        }
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&transaction)
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_request(&transaction, &command)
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
            self.authorizer
                .authorize_request(&transaction, &command)
                .await?;
            transaction.commit().await.map_err(store_error)?;
            return replay_request(&operation);
        }
        // Fence both previous desired and new topology locators in one
        // lexical order before locking the singleton. A removed target can
        // be the very installation that proves the previous set stale.
        let state = lock_desired_state_with_installations(
            &transaction,
            topology
                .assignments
                .iter()
                .map(|target| target.installation_id),
        )
        .await?;
        if state.revision != command.expected_reconciliation_state_revision {
            return Err(ModuleArtifactNodeReconciliationError::RevisionConflict {
                expected: command.expected_reconciliation_state_revision,
                current: state.revision,
            });
        }
        let prior_desired = match state.desired_id {
            Some(reconciliation_id) => {
                Some(load_reconciliation(&transaction, reconciliation_id, true).await?)
            }
            None => None,
        };
        let stale_desired = if let Some(prior) = prior_desired.as_ref().filter(|row| {
            matches!(
                row.status,
                ModuleArtifactNodeReconciliationStatus::Preparing
                    | ModuleArtifactNodeReconciliationStatus::Activating
            )
        }) {
            if state.observed_id == Some(prior.reconciliation_id) {
                return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
            }
            if !inflight_installation_identity_is_stale(&transaction, prior).await? {
                return Err(ModuleArtifactNodeReconciliationError::ReconciliationInProgress);
            }
            Some(prior)
        } else {
            None
        };
        let resolved_assignments =
            resolve_assignment_identities(&transaction, &topology, true).await?;
        let readiness_revision = deployment_readiness_revision(
            &command.policy_revision,
            &topology.topology_digest,
            &resolved_assignments,
        )?;
        let predecessor = match state.observed_id {
            Some(reconciliation_id) => {
                Some(load_reconciliation(&transaction, reconciliation_id, true).await?)
            }
            None => None,
        };
        if predecessor.as_ref().is_some_and(|reconciliation| {
            reconciliation.status != ModuleArtifactNodeReconciliationStatus::Converged
        }) {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
        if state.converged_id().is_some()
            && predecessor.as_ref().is_some_and(|reconciliation| {
                reconciliation.status == ModuleArtifactNodeReconciliationStatus::Converged
                    && reconciliation.topology_digest == topology.topology_digest
                    && reconciliation.policy_revision == readiness_revision
                    && reconciliation_matches_identities(reconciliation, &resolved_assignments)
            })
        {
            return Err(ModuleArtifactNodeReconciliationError::NoReconciliationChange);
        }
        let reconciliation_revision = next_reconciliation_revision(&transaction).await?;
        // Reserve a separate revision for the old failure, but keep both
        // mutations and both events in this single transaction.
        let mut expected_state_revision = state.revision;
        let settled = if let Some(prior) = stale_desired {
            let failure = ModuleReconciliationFailure {
                code: "stale_installation_identity".into(),
                detail: "An admitted installation identity no longer matches this desired reconciliation".into(),
            };
            let terminal_revision = next_state_revision(expected_state_revision)?;
            update_reconciliation_status(
                &transaction,
                prior.reconciliation_id,
                prior.status,
                ModuleArtifactNodeReconciliationStatus::Failed,
                Some(&failure),
            )
            .await?;
            advance_state(
                &transaction,
                expected_state_revision,
                terminal_revision,
                state.desired_id,
                state.observed_id,
            )
            .await?;
            self.infrastructure
                .write_event(
                    &transaction,
                    self.infrastructure.event_envelope_for_command(
                        &command.context,
                        DomainEvent::ModuleArtifactNodeReconciliationStatusChanged {
                            reconciliation_id: prior.reconciliation_id,
                            reconciliation_revision: prior.reconciliation_revision,
                            reconciliation_state_revision: terminal_revision,
                            status: ModuleArtifactNodeReconciliationStatus::Failed
                                .as_str()
                                .into(),
                            observed_reconciliation_id: state.observed_id,
                            failure_code: Some(failure.code.clone()),
                        },
                    ),
                )
                .await
                .map_err(store_error)?;
            expected_state_revision = terminal_revision;
            let mut terminal = prior.clone();
            terminal.status = ModuleArtifactNodeReconciliationStatus::Failed;
            terminal.failure = Some(failure);
            // Keep the old exact claim and observation history. A terminal
            // owner failure does not prove physical worker quiescence.
            Some(terminal)
        } else {
            None
        };
        let reconciliation_state_revision = next_state_revision(expected_state_revision)?;
        let reconciliation_id = self.infrastructure.new_id();
        insert_reconciliation(
            &transaction,
            reconciliation_id,
            predecessor
                .as_ref()
                .map(|reconciliation| reconciliation.reconciliation_id),
            reconciliation_revision,
            &topology,
            &command,
            &readiness_revision,
        )
        .await?;
        insert_assignments(
            &transaction,
            reconciliation_id,
            &readiness_revision,
            &resolved_assignments,
        )
        .await?;
        advance_state(
            &transaction,
            expected_state_revision,
            reconciliation_state_revision,
            Some(reconciliation_id),
            state.observed_id,
        )
        .await?;
        let receipt = ModuleArtifactNodeReconciliationReceipt {
            reconciliation_id,
            reconciliation_revision,
            reconciliation_state_revision,
            status: ModuleArtifactNodeReconciliationStatus::Preparing,
            created: true,
        };
        complete_request_operation(&transaction, command.context.idempotency_key, &receipt).await?;
        self.infrastructure
            .write_event(
                &transaction,
                self.infrastructure.event_envelope_for_command(
                    &command.context,
                    DomainEvent::ModuleArtifactNodeReconciliationRequested {
                        reconciliation_id,
                        predecessor_reconciliation_id: predecessor
                            .as_ref()
                            .map(|reconciliation| reconciliation.reconciliation_id),
                        reconciliation_revision,
                        reconciliation_state_revision,
                        topology_digest: topology.topology_digest.clone(),
                        policy_revision: readiness_revision.clone(),
                        target_assignments: u32::try_from(resolved_assignments.len())
                            .map_err(|_| ModuleArtifactNodeReconciliationError::InvalidTopology)?,
                    },
                ),
            )
            .await
            .map_err(store_error)?;
        self.authorizer
            .authorize_request(&transaction, &command)
            .await?;
        let persisted_state = load_state(&transaction, true).await?;
        let persisted = load_reconciliation(&transaction, reconciliation_id, true).await?;
        if persisted_state
            != (ModuleDesiredObservedState {
                revision: reconciliation_state_revision,
                desired_id: Some(reconciliation_id),
                observed_id: state.observed_id,
            })
            || persisted.reconciliation_revision != reconciliation_revision
            || persisted.predecessor_reconciliation_id
                != predecessor.as_ref().map(|row| row.reconciliation_id)
            || persisted.topology_digest != topology.topology_digest
            || persisted.topology_reference != topology.topology_reference
            || persisted.policy_revision != readiness_revision
            || persisted.requested_by != command.context.actor_id
            || persisted.status != ModuleArtifactNodeReconciliationStatus::Preparing
            || persisted.failure.is_some()
            || !reconciliation_matches_identities(&persisted, &resolved_assignments)
            || persisted.assignments.iter().any(|row| {
                row.phase != ModuleReconciliationPhase::Pending
                    || row.observation_revision != 0
                    || row.active_claim_id.is_some()
                    || row.claimed_by_agent.is_some()
                    || row.claim_expires_at.is_some()
                    || row.health_evidence.is_some()
                    || row.failure.is_some()
                    || row.reported_by.is_some()
                    || row.last_report_digest.is_some()
                    || row.policy_revision != readiness_revision
            })
            || load_deployment_intent_revision(&transaction, reconciliation_id).await?
                != command.policy_revision
        {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
        validate_reconciliation_installation_identities(&transaction, &persisted).await?;
        if let Some(terminal) = settled
            && (load_reconciliation(&transaction, terminal.reconciliation_id, true).await?
                != terminal
                || !inflight_installation_identity_is_stale(&transaction, &terminal).await?)
        {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }

        if let Some(observed) = predecessor
            && load_reconciliation(&transaction, observed.reconciliation_id, true).await?
                != observed
        {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
        let completed = load_operation(
            &transaction,
            command.context.idempotency_key,
            "request",
            &request_digest,
            &principal_id,
            Some(&command.context),
        )
        .await?
        .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?;
        if replay_request(&completed)?
            != (ModuleArtifactNodeReconciliationReceipt {
                created: false,
                ..receipt.clone()
            })
        {
            return Err(ModuleArtifactNodeReconciliationError::IdempotencyConflict);
        }
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }

    /// Claims one exact owner-issued assignment. A stale lease may be
    /// reclaimed by the same or a replacement authenticated agent.
    pub async fn claim_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentClaimCommand,
    ) -> Result<Option<ModuleArtifactNodeAssignmentWorkItem>, ModuleArtifactNodeReconciliationError>
    {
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
        let state = lock_desired_state_after_slugs(&transaction).await?;
        let Some(reconciliation_id) = state.desired_id else {
            transaction.commit().await.map_err(store_error)?;
            return Ok(None);
        };
        let reconciliation = load_reconciliation(&transaction, reconciliation_id, true).await?;
        if !reconciliation.status.is_claimable() {
            transaction.commit().await.map_err(store_error)?;
            return Ok(None);
        }
        validate_reconciliation_installation_identities(&transaction, &reconciliation).await?;
        let selection_time = assignment_lease_database_now(&transaction).await?;
        let Some(mut assignment) = load_next_assignment_for_node(
            &transaction,
            reconciliation_id,
            command.node_id,
            &command.agent_id,
            &selection_time,
        )
        .await?
        else {
            transaction.commit().await.map_err(store_error)?;
            return Ok(None);
        };
        // Recheck against the database clock after selecting and locking the row.
        let now = assignment_lease_database_now(&transaction).await?;
        if let Some((claim_id, lease_expires_at)) =
            replayable_assignment_claim(&assignment, &command.agent_id, now)
        {
            let payload_generation_id =
                claim_payload_generation(&transaction, reconciliation_id, claim_id).await?;
            self.authorizer
                .authorize_assignment_claim(&transaction, &command)
                .await?;
            let lease_issued_at = verify_claim_settlement(
                &transaction,
                reconciliation_id,
                &assignment,
                payload_generation_id,
            )
            .await?;
            transaction.commit().await.map_err(store_error)?;
            return Ok(Some(ModuleArtifactNodeAssignmentWorkItem {
                claim_id,
                lease_issued_at,
                lease_expires_at,
                expected_observation_revision: assignment.observation_revision,
                reconciliation: work_identity(&reconciliation),
                assignment,
                payload_generation_id,
            }));
        }
        let claim_id = self.infrastructure.new_id();
        let lease_expires_at = claim_assignment(
            &transaction,
            reconciliation_id,
            &assignment,
            claim_id,
            &command.agent_id,
        )
        .await?;
        assignment.active_claim_id = Some(claim_id);
        assignment.claimed_by_agent = Some(command.agent_id.clone());
        assignment.claim_expires_at = Some(lease_expires_at);
        let payload_generation_id =
            bind_claim_payload(&transaction, reconciliation_id, claim_id, &assignment).await?;
        self.authorizer
            .authorize_assignment_claim(&transaction, &command)
            .await?;
        let lease_issued_at = verify_claim_settlement(
            &transaction,
            reconciliation_id,
            &assignment,
            payload_generation_id,
        )
        .await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(Some(ModuleArtifactNodeAssignmentWorkItem {
            claim_id,
            lease_issued_at,
            lease_expires_at,
            expected_observation_revision: assignment.observation_revision,
            reconciliation: work_identity(&reconciliation),
            assignment,
            payload_generation_id,
        }))
    }

    /// Renews a still-current claim without mutating desired or observed state.
    pub async fn heartbeat_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentHeartbeatCommand,
    ) -> Result<ModuleArtifactNodeAssignmentHeartbeatReceipt, ModuleArtifactNodeReconciliationError>
    {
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
        // Resolve and fence the desired installation slugs before the state
        // row, just as claim_assignment does.
        let state = lock_desired_state_after_slugs(&transaction).await?;
        let reconciliation_id = state
            .desired_id
            .ok_or(ModuleArtifactNodeReconciliationError::ClaimConflict)?;
        let reconciliation = load_reconciliation(&transaction, reconciliation_id, true).await?;
        if !reconciliation.status.is_claimable() {
            return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
        }
        validate_reconciliation_installation_identities(&transaction, &reconciliation).await?;
        let mut expected = reconciliation
            .assignments
            .iter()
            .find(|row| {
                row.active_claim_id == Some(command.claim_id)
                    && row.claimed_by_agent.as_deref() == Some(command.agent_id.as_str())
            })
            .cloned()
            .ok_or(ModuleArtifactNodeReconciliationError::ClaimConflict)?;
        let (previous_expiry, lease_expires_at) =
            heartbeat_assignment(&transaction, reconciliation_id, &command).await?;
        if expected.claim_expires_at != Some(previous_expiry) {
            return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
        }
        expected.claim_expires_at = Some(lease_expires_at);
        let payload_generation_id =
            claim_payload_generation(&transaction, reconciliation_id, command.claim_id).await?;
        self.authorizer
            .authorize_assignment_heartbeat(&transaction, &command)
            .await?;
        let lease_issued_at = verify_claim_settlement(
            &transaction,
            reconciliation_id,
            &expected,
            payload_generation_id,
        )
        .await?;
        if lease_issued_at >= previous_expiry {
            return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
        }
        transaction.commit().await.map_err(store_error)?;
        Ok(ModuleArtifactNodeAssignmentHeartbeatReceipt {
            claim_id: command.claim_id,
            lease_issued_at,
            lease_expires_at,
        })
    }

    /// Records one fenced node observation. An agent cannot report `active`:
    /// after every required assignment is healthy, this owner atomically marks
    /// the complete set active and advances the observed reconciliation head.
    pub async fn report(
        &self,
        command: ModuleArtifactNodeAssignmentReport,
    ) -> Result<ModuleArtifactNodeAssignmentReportReceipt, ModuleArtifactNodeReconciliationError>
    {
        validate_report(&command)?;
        let request_digest =
            crate::idempotency::semantic_request_digest(&command).map_err(digest_error)?;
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
            self.authorizer
                .authorize_report(&transaction, &command)
                .await?;
            transaction.commit().await.map_err(store_error)?;
            return replay_report(&operation);
        }
        let state = lock_desired_state_after_slugs(&transaction).await?;
        if state.desired_id != Some(command.reconciliation_id) {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
        let reconciliation =
            load_reconciliation(&transaction, command.reconciliation_id, true).await?;
        if matches!(
            reconciliation.status,
            ModuleArtifactNodeReconciliationStatus::Failed
                | ModuleArtifactNodeReconciliationStatus::Superseded
        ) {
            return Err(ModuleArtifactNodeReconciliationError::TerminalReconciliation);
        }
        let assignment = load_assignment(
            &transaction,
            command.reconciliation_id,
            command.node_id,
            command.installation_id,
            true,
        )
        .await?;
        validate_report_identity(&command, &assignment)?;
        validate_current_assignment_identity(&transaction, &assignment, true).await?;
        let now = assignment_lease_database_now(&transaction).await?;
        let original_expiry = assignment
            .claim_expires_at
            .ok_or(ModuleArtifactNodeReconciliationError::ClaimConflict)?;
        if assignment.active_claim_id != Some(command.claim_id)
            || assignment.claimed_by_agent.as_deref() != Some(command.agent_id.as_str())
            || original_expiry <= now
        {
            return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
        }
        if claim_payload_generation(&transaction, command.reconciliation_id, command.claim_id)
            .await?
            != command.payload_generation_id
        {
            return Err(ModuleArtifactNodeReconciliationError::ObservationIdentityMismatch);
        }
        if assignment.observation_revision != command.expected_observation_revision {
            return Err(
                ModuleArtifactNodeReconciliationError::ObservationRevisionConflict {
                    expected: command.expected_observation_revision,
                    current: assignment.observation_revision,
                },
            );
        }
        let settled_phase = settled_assignment_phase(assignment.phase, command.phase)?;
        if (assignment.phase == ModuleReconciliationPhase::Active
            && !matches!(
                reconciliation.status,
                ModuleArtifactNodeReconciliationStatus::Converged
                    | ModuleArtifactNodeReconciliationStatus::Degraded
            ))
            || (assignment.phase == ModuleReconciliationPhase::Healthy
                && !matches!(
                    reconciliation.status,
                    ModuleArtifactNodeReconciliationStatus::Preparing
                        | ModuleArtifactNodeReconciliationStatus::Activating
                ))
        {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
        let observation_revision = assignment
            .observation_revision
            .checked_add(1)
            .ok_or(ModuleArtifactNodeReconciliationError::RevisionOverflow)?;
        update_assignment(
            &transaction,
            &command,
            settled_phase,
            observation_revision,
            &request_digest,
            &now,
        )
        .await?;

        let phase_counts = load_phase_counts(&transaction, command.reconciliation_id).await?;
        let target_assignments = usize::from(reconciliation.target_assignment_count);
        let mut next_status = reconciliation.status;
        let mut reconciliation_state_revision = state.revision;
        let mut observed_reconciliation_id = state.observed_id;
        let mut status_failure = None;
        if command.phase == ModuleReconciliationPhase::Failed {
            status_failure = command.failure.clone();
            next_status = if reconciliation.status
                == ModuleArtifactNodeReconciliationStatus::Converged
            {
                observed_reconciliation_id = None;
                ModuleArtifactNodeReconciliationStatus::Degraded
            } else if reconciliation.status == ModuleArtifactNodeReconciliationStatus::Degraded {
                ModuleArtifactNodeReconciliationStatus::Degraded
            } else {
                ModuleArtifactNodeReconciliationStatus::Failed
            };
        } else if reconciliation.status == ModuleArtifactNodeReconciliationStatus::Preparing
            && phase_counts.prepared + phase_counts.healthy == target_assignments
        {
            if phase_counts.healthy == target_assignments {
                validate_reconciliation_installation_identities(&transaction, &reconciliation)
                    .await?;
                activate_healthy_assignments(&transaction, command.reconciliation_id).await?;
                next_status = ModuleArtifactNodeReconciliationStatus::Converged;
                observed_reconciliation_id = Some(reconciliation.reconciliation_id);
            } else {
                next_status = ModuleArtifactNodeReconciliationStatus::Activating;
            }
        } else if reconciliation.status == ModuleArtifactNodeReconciliationStatus::Activating
            && phase_counts.healthy == target_assignments
        {
            validate_reconciliation_installation_identities(&transaction, &reconciliation).await?;
            activate_healthy_assignments(&transaction, command.reconciliation_id).await?;
            next_status = ModuleArtifactNodeReconciliationStatus::Converged;
            observed_reconciliation_id = Some(reconciliation.reconciliation_id);
        }
        if next_status != reconciliation.status {
            reconciliation_state_revision = state
                .revision
                .checked_add(1)
                .ok_or(ModuleArtifactNodeReconciliationError::RevisionOverflow)?;
            update_reconciliation_status(
                &transaction,
                reconciliation.reconciliation_id,
                reconciliation.status,
                next_status,
                status_failure.as_ref(),
            )
            .await?;
            if next_status == ModuleArtifactNodeReconciliationStatus::Converged
                && let Some(previous_observed) = state.observed_id.filter(|reconciliation_id| {
                    *reconciliation_id != reconciliation.reconciliation_id
                })
            {
                supersede_reconciliation(&transaction, previous_observed).await?;
            }
            advance_state(
                &transaction,
                state.revision,
                reconciliation_state_revision,
                state.desired_id,
                observed_reconciliation_id,
            )
            .await?;
        }
        let receipt = ModuleArtifactNodeAssignmentReportReceipt {
            reconciliation_id: reconciliation.reconciliation_id,
            reconciliation_revision: reconciliation.reconciliation_revision,
            reconciliation_state_revision,
            reconciliation_status: next_status,
            node_id: command.node_id,
            installation_id: command.installation_id,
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
                    DomainEvent::ModuleArtifactNodeAssignmentObserved {
                        reconciliation_id: reconciliation.reconciliation_id,
                        node_id: command.node_id,
                        installation_id: command.installation_id,
                        release_digest: command.release_digest.clone(),
                        reporter_id: command.agent_id.clone(),
                        observation_revision,
                        phase: command.phase.as_str().to_string(),
                        report_digest: request_digest.clone(),
                    },
                ),
            )
            .await
            .map_err(store_error)?;
        if next_status != reconciliation.status {
            self.infrastructure
                .write_event(
                    &transaction,
                    self.infrastructure.event_envelope(
                        None,
                        None,
                        DomainEvent::ModuleArtifactNodeReconciliationStatusChanged {
                            reconciliation_id: reconciliation.reconciliation_id,
                            reconciliation_revision: reconciliation.reconciliation_revision,
                            reconciliation_state_revision,
                            status: next_status.as_str().to_string(),
                            observed_reconciliation_id,
                            failure_code: status_failure
                                .as_ref()
                                .map(|failure| failure.code.clone()),
                        },
                    ),
                )
                .await
                .map_err(store_error)?;
        }
        self.authorizer
            .authorize_report(&transaction, &command)
            .await?;
        // The outbox writer is inside the transaction; after it settles the
        // exact observed rows, heads and operation receipt still must agree.
        let mut expected = reconciliation.clone();
        expected.status = next_status;
        if next_status != reconciliation.status {
            expected.failure = status_failure;
        }
        let reported = expected
            .assignments
            .iter_mut()
            .find(|row| {
                row.node_id == command.node_id && row.installation_id == command.installation_id
            })
            .ok_or(ModuleArtifactNodeReconciliationError::AssignmentNotFound)?;
        reported.phase = settled_phase;
        reported.observation_revision = observation_revision;
        reported.health_evidence = command.health_evidence.clone();
        reported.failure = command.failure.clone();
        reported.reported_by = Some(command.agent_id.clone());
        reported.last_report_digest = Some(request_digest.clone());
        reported.active_claim_id = None;
        reported.claimed_by_agent = None;
        reported.claim_expires_at = None;
        if next_status == ModuleArtifactNodeReconciliationStatus::Converged
            && reconciliation.status != next_status
        {
            for row in &mut expected.assignments {
                if row.phase == ModuleReconciliationPhase::Healthy {
                    row.phase = ModuleReconciliationPhase::Active;
                }
            }
        }
        let persisted = load_reconciliation(&transaction, command.reconciliation_id, true).await?;
        let persisted_state = load_state(&transaction, true).await?;
        if persisted != expected
            || persisted_state
                != (ModuleDesiredObservedState {
                    revision: reconciliation_state_revision,
                    desired_id: state.desired_id,
                    observed_id: observed_reconciliation_id,
                })
        {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
        if next_status == ModuleArtifactNodeReconciliationStatus::Converged
            && reconciliation.status != next_status
        {
            validate_reconciliation_installation_identities(&transaction, &persisted).await?;
            if let Some(previous) = state
                .observed_id
                .filter(|id| *id != reconciliation.reconciliation_id)
                && load_reconciliation(&transaction, previous, true)
                    .await?
                    .status
                    != ModuleArtifactNodeReconciliationStatus::Superseded
            {
                return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
            }
        } else {
            validate_current_assignment_identity(&transaction, &assignment, true).await?;
        }
        if current_payload_generation(&transaction, &command.payload_digest).await?
            != command.payload_generation_id
        {
            return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
        }
        let completed = load_operation(
            &transaction,
            command.idempotency_key,
            "report",
            &request_digest,
            &command.agent_id,
            None,
        )
        .await?
        .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?;
        if replay_report(&completed)?
            != (ModuleArtifactNodeAssignmentReportReceipt {
                created: false,
                ..receipt.clone()
            })
        {
            return Err(ModuleArtifactNodeReconciliationError::IdempotencyConflict);
        }
        ensure_assignment_lease_live(&transaction, original_expiry).await?;
        transaction.commit().await.map_err(store_error)?;
        Ok(receipt)
    }

    pub async fn state(
        &self,
    ) -> Result<ModuleDesiredObservedState, ModuleArtifactNodeReconciliationError> {
        load_state(&self.db, false).await
    }

    pub async fn get(
        &self,
        reconciliation_id: Uuid,
    ) -> Result<ModuleArtifactNodeReconciliation, ModuleArtifactNodeReconciliationError> {
        if reconciliation_id.is_nil() {
            return Err(ModuleArtifactNodeReconciliationError::InvalidCommand);
        }
        load_reconciliation(&self.db, reconciliation_id, false).await
    }
}

#[async_trait]
impl<A, T> ModuleArtifactNodeAgentPort for SeaOrmModuleArtifactNodeReconciliationService<A, T>
where
    A: ModuleArtifactNodeReconciliationAuthorizer,
    T: ModuleArtifactNodeTopologyResolver,
{
    async fn claim_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentClaimCommand,
    ) -> Result<Option<ModuleArtifactNodeAssignmentWorkItem>, ModuleArtifactNodeReconciliationError>
    {
        Self::claim_assignment(self, command).await
    }

    async fn heartbeat_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentHeartbeatCommand,
    ) -> Result<ModuleArtifactNodeAssignmentHeartbeatReceipt, ModuleArtifactNodeReconciliationError>
    {
        Self::heartbeat_assignment(self, command).await
    }

    async fn report_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentReport,
    ) -> Result<ModuleArtifactNodeAssignmentReportReceipt, ModuleArtifactNodeReconciliationError>
    {
        Self::report(self, command).await
    }
}

#[async_trait]
impl ModuleArtifactNodeAgentPort for SeaOrmModuleArtifactNodeAgentService {
    async fn claim_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentClaimCommand,
    ) -> Result<Option<ModuleArtifactNodeAssignmentWorkItem>, ModuleArtifactNodeReconciliationError>
    {
        self.inner.claim_assignment(command).await
    }

    async fn heartbeat_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentHeartbeatCommand,
    ) -> Result<ModuleArtifactNodeAssignmentHeartbeatReceipt, ModuleArtifactNodeReconciliationError>
    {
        self.inner.heartbeat_assignment(command).await
    }

    async fn report_assignment(
        &self,
        command: ModuleArtifactNodeAssignmentReport,
    ) -> Result<ModuleArtifactNodeAssignmentReportReceipt, ModuleArtifactNodeReconciliationError>
    {
        self.inner.report(command).await
    }
}

#[derive(Serialize)]
struct TopologyDigestInput<'a> {
    contract: &'static str,
    topology_reference: &'a str,
    assignments: &'a [ModuleArtifactNodeAssignmentTarget],
}

/// Computes the canonical topology digest that guards target selection.
pub fn module_artifact_node_topology_digest(
    topology_reference: &str,
    assignments: &[ModuleArtifactNodeAssignmentTarget],
) -> Result<String, ModuleArtifactNodeReconciliationError> {
    digest_json(&TopologyDigestInput {
        contract: TOPOLOGY_DIGEST_CONTRACT,
        topology_reference,
        assignments,
    })
    .map_err(digest_error)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct ResolvedAssignment {
    target: ModuleArtifactNodeAssignmentTarget,
    identity: InstallationIdentity,
}

/// Identity reloaded from the installation/admission owner tables. It does not
/// carry a node because node placement belongs to the topology resolver, never
/// to an installation record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct InstallationIdentity {
    installation_scope: ModuleArtifactNodeInstallationScope,
    release_digest: String,
    payload_digest: String,
    payload_kind: ArtifactPayloadKind,
    payload_media_type: String,
    admission_revision: u64,
    dependency_graph_revision: u64,
    dependency_graph_digest: String,
    capability_grant_revision: u64,
    executor_abi: String,
}

impl InstallationIdentity {
    fn matches_assignment(&self, assignment: &ModuleArtifactNodeAssignment) -> bool {
        self.installation_scope == assignment.installation_scope
            && self.release_digest == assignment.release_digest
            && self.payload_digest == assignment.payload_digest
            && self.payload_kind == assignment.payload_kind
            && self.payload_media_type == assignment.payload_media_type
            && self.admission_revision == assignment.admission_revision
            && self.dependency_graph_revision == assignment.dependency_graph_revision
            && self.dependency_graph_digest == assignment.dependency_graph_digest
            && self.capability_grant_revision == assignment.capability_grant_revision
            && self.executor_abi == assignment.executor_abi
    }
}

#[derive(Clone, Debug)]
struct OperationRecord {
    operation_kind: String,
    request_digest: String,
    principal_id: String,
    reconciliation_id: Option<Uuid>,
    reconciliation_revision: Option<u64>,
    reconciliation_state_revision: Option<u64>,
    reconciliation_status: Option<ModuleArtifactNodeReconciliationStatus>,
    node_id: Option<Uuid>,
    installation_id: Option<Uuid>,
    observation_revision: Option<u64>,
    assignment_phase: Option<ModuleReconciliationPhase>,
    completed: bool,
}

struct OperationCompletion {
    reconciliation_id: Uuid,
    reconciliation_revision: u64,
    reconciliation_state_revision: u64,
    reconciliation_status: ModuleArtifactNodeReconciliationStatus,
    node_id: Option<Uuid>,
    installation_id: Option<Uuid>,
    observation_revision: Option<u64>,
    assignment_phase: Option<ModuleReconciliationPhase>,
}

#[derive(Default)]
struct PhaseCounts {
    prepared: usize,
    healthy: usize,
}

#[derive(Debug, Error)]
pub enum ModuleArtifactNodeReconciliationError {
    #[error("artifact node reconciliation command is invalid")]
    InvalidCommand,
    #[error("artifact node identity must be a non-nil UUID")]
    InvalidNodeIdentity,
    #[error("artifact runtime installation identity is invalid")]
    InvalidRuntimeIdentity,
    #[error("artifact node reconciliation topology is invalid")]
    InvalidTopology,
    #[error("artifact node reconciliation topology does not match the requested digest")]
    TopologyDigestMismatch,
    #[error("artifact node topology resolution failed: {0}")]
    TopologyResolution(#[from] ModuleArtifactNodeTopologyResolveError),
    #[error(
        "artifact node reconciliation state revision conflict: expected {expected}, current {current}"
    )]
    RevisionConflict { expected: u64, current: u64 },
    #[error(
        "artifact node assignment observation revision conflict: expected {expected}, current {current}"
    )]
    ObservationRevisionConflict { expected: u64, current: u64 },
    #[error("an artifact node reconciliation is already preparing or activating")]
    ReconciliationInProgress,
    #[error("artifact node reconciliation does not change topology, policy, or admitted identity")]
    NoReconciliationChange,
    #[error("artifact node reconciliation is stale")]
    StaleReconciliation,
    #[error("artifact node reconciliation is terminal")]
    TerminalReconciliation,
    #[error("artifact node reconciliation was not found")]
    ReconciliationNotFound,
    #[error("artifact node reconciliation assignment was not found")]
    AssignmentNotFound,
    #[error("artifact node has no current active observed assignment for this installation")]
    AssignmentUnavailable,
    #[error("artifact node assignment claim conflicts or has expired")]
    ClaimConflict,
    #[error("artifact node assignment lease overflow")]
    LeaseOverflow,
    #[error("artifact node assignment report identity does not match the desired assignment")]
    ObservationIdentityMismatch,
    #[error("artifact node assignment phase transition is invalid")]
    InvalidTransition,
    #[error("artifact node reconciliation idempotency key conflicts with another command")]
    IdempotencyConflict,
    #[error("artifact node reconciliation revision overflow")]
    RevisionOverflow,
    #[error("artifact node reconciliation authorization denied: {0}")]
    AuthorizationDenied(String),
    #[error("artifact node reconciliation store failed: {0}")]
    Store(String),
}

fn validate_request(
    command: &ModuleArtifactNodeReconciliationRequest,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    if !valid_digest(&command.policy_revision)
        || !valid_digest(&command.topology_digest)
        || !valid_platform_command_context(&command.context)
    {
        return Err(ModuleArtifactNodeReconciliationError::InvalidCommand);
    }
    Ok(())
}

fn valid_platform_command_context(context: &ModuleCommandContext) -> bool {
    context.tenant_id.is_none() && context.validate().is_ok()
}

fn validate_topology(
    topology: &ModuleArtifactNodeTopologySnapshot,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    if !valid_reference(&topology.topology_reference)
        || topology.topology_reference.len() > MAX_REFERENCE_BYTES
        || !valid_digest(&topology.topology_digest)
        || topology.assignments.is_empty()
        || topology.assignments.len() > MAX_TARGET_ASSIGNMENTS
        || topology
            .assignments
            .iter()
            .any(|assignment| assignment.node_id.is_nil() || assignment.installation_id.is_nil())
        || topology.assignments.windows(2).any(|assignments| {
            assignment_sort_key(&assignments[0]) >= assignment_sort_key(&assignments[1])
        })
    {
        return Err(ModuleArtifactNodeReconciliationError::InvalidTopology);
    }
    let expected =
        module_artifact_node_topology_digest(&topology.topology_reference, &topology.assignments)?;
    if topology.topology_digest != expected {
        return Err(ModuleArtifactNodeReconciliationError::InvalidTopology);
    }
    Ok(())
}

fn assignment_sort_key(assignment: &ModuleArtifactNodeAssignmentTarget) -> (Uuid, Uuid) {
    (assignment.node_id, assignment.installation_id)
}

fn validate_assignment_claim(
    command: &ModuleArtifactNodeAssignmentClaimCommand,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    if command.node_id.is_nil() || !valid_text(&command.agent_id, MAX_AGENT_ID_BYTES) {
        return Err(ModuleArtifactNodeReconciliationError::InvalidCommand);
    }
    Ok(())
}

fn validate_assignment_heartbeat(
    command: &ModuleArtifactNodeAssignmentHeartbeatCommand,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    if command.claim_id.is_nil() || !valid_text(&command.agent_id, MAX_AGENT_ID_BYTES) {
        return Err(ModuleArtifactNodeReconciliationError::InvalidCommand);
    }
    Ok(())
}

fn validate_report(
    command: &ModuleArtifactNodeAssignmentReport,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let health_evidence_valid = command.health_evidence.as_ref().is_none_or(|evidence| {
        valid_reference(&evidence.reference)
            && evidence.reference.len() <= MAX_REFERENCE_BYTES
            && valid_digest(&evidence.digest)
    });
    let failure_valid = command.failure.as_ref().is_none_or(|failure| {
        valid_text(&failure.code, MAX_FAILURE_CODE_BYTES)
            && valid_text(&failure.detail, MAX_FAILURE_DETAIL_BYTES)
    });
    let agent_reportable_phase = matches!(
        command.phase,
        ModuleReconciliationPhase::Prepared
            | ModuleReconciliationPhase::Healthy
            | ModuleReconciliationPhase::Failed
    );
    if command.claim_id.is_nil()
        || command.reconciliation_id.is_nil()
        || command.node_id.is_nil()
        || command.installation_id.is_nil()
        || !agent_reportable_phase
        || !command
            .phase
            .permits_report_payload(command.health_evidence.is_some(), command.failure.is_some())
        || !health_evidence_valid
        || !failure_valid
        || !valid_digest(&command.release_digest)
        || !valid_digest(&command.payload_digest)
        || command.payload_generation_id.is_some_and(|id| id.is_nil())
        || !valid_text(&command.payload_media_type, MAX_PAYLOAD_MEDIA_TYPE_BYTES)
        || command.admission_revision == 0
        || command.dependency_graph_revision == 0
        || !valid_digest(&command.dependency_graph_digest)
        || command.capability_grant_revision == 0
        || !valid_text(&command.executor_abi, MAX_EXECUTOR_ABI_BYTES)
        || !valid_digest(&command.policy_revision)
        || !valid_text(&command.agent_id, MAX_AGENT_ID_BYTES)
        || command.idempotency_key.is_nil()
    {
        return Err(ModuleArtifactNodeReconciliationError::InvalidCommand);
    }
    Ok(())
}

/// This owner treats a Healthy report of an already healthy/active
/// assignment as renewed evidence, not an agent-authored phase transition.
/// An agent never grants Active or restores a Failed assignment.
fn settled_assignment_phase(
    current: ModuleReconciliationPhase,
    next: ModuleReconciliationPhase,
) -> Result<ModuleReconciliationPhase, ModuleArtifactNodeReconciliationError> {
    if next == ModuleReconciliationPhase::Healthy
        && matches!(
            current,
            ModuleReconciliationPhase::Healthy | ModuleReconciliationPhase::Active
        )
    {
        return Ok(current);
    }
    if !current.allows_standard_transition_to(next) {
        return Err(ModuleArtifactNodeReconciliationError::InvalidTransition);
    }
    Ok(next)
}

/// A deployment revision is derived by the owner, not supplied by a tenant
/// or copied from a serving-policy digest. Its inputs are immutable and
/// ordered by canonical topology order.
fn deployment_readiness_revision(
    intent: &str,
    topology_digest: &str,
    assignments: &[ResolvedAssignment],
) -> Result<String, ModuleArtifactNodeReconciliationError> {
    if !valid_digest(intent) || !valid_digest(topology_digest) || assignments.is_empty() {
        return Err(ModuleArtifactNodeReconciliationError::InvalidTopology);
    }
    digest_json(&serde_json::json!({
        "contract": "rustok.artifact_node_deployment_readiness.v1",
        "deployment_intent_revision": intent,
        "topology_digest": topology_digest,
        "assignments": assignments,
    }))
    .map_err(digest_error)
}

/// Read the frozen deployment intent. A missing historical intent is not
/// authority for either desired settlement or serving.
async fn load_deployment_intent_revision(
    db: &impl ConnectionTrait,
    reconciliation_id: Uuid,
) -> Result<String, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(db.get_database_backend()).map_err(store_error)?;
    let row = db.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT deployment_intent_revision FROM module_artifact_node_reconciliations WHERE reconciliation_id = {}", backend.placeholder(1)),
        vec![backend.uuid_value(reconciliation_id)],
    )).await.map_err(store_error)?
        .ok_or(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)?;
    let intent: Option<String> = row
        .try_get("", "deployment_intent_revision")
        .map_err(store_error)?;
    intent.ok_or(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)
}

/// Reconstruct the digest from the persisted owner-issued set. Only a
/// converged observed set can satisfy the serving contract.
async fn load_deployment_readiness_revision(
    db: &impl ConnectionTrait,
    reconciliation_id: Uuid,
) -> Result<String, ModuleArtifactNodeReconciliationError> {
    let intent = load_deployment_intent_revision(db, reconciliation_id).await?;
    let reconciliation = load_reconciliation(db, reconciliation_id, false).await?;
    if reconciliation.status != ModuleArtifactNodeReconciliationStatus::Converged {
        return Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable);
    }
    let mut targets = Vec::with_capacity(reconciliation.assignments.len());
    let mut resolved = Vec::with_capacity(reconciliation.assignments.len());
    for assignment in &reconciliation.assignments {
        if assignment.phase != ModuleReconciliationPhase::Active
            || assignment.policy_revision != reconciliation.policy_revision
        {
            return Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable);
        }
        let target = ModuleArtifactNodeAssignmentTarget {
            node_id: assignment.node_id,
            installation_id: assignment.installation_id,
        };
        targets.push(target.clone());
        resolved.push(ResolvedAssignment {
            target,
            identity: InstallationIdentity {
                installation_scope: assignment.installation_scope,
                release_digest: assignment.release_digest.clone(),
                payload_digest: assignment.payload_digest.clone(),
                payload_kind: assignment.payload_kind,
                payload_media_type: assignment.payload_media_type.clone(),
                admission_revision: assignment.admission_revision,
                dependency_graph_revision: assignment.dependency_graph_revision,
                dependency_graph_digest: assignment.dependency_graph_digest.clone(),
                capability_grant_revision: assignment.capability_grant_revision,
                executor_abi: assignment.executor_abi.clone(),
            },
        });
    }
    validate_topology(&ModuleArtifactNodeTopologySnapshot {
        topology_reference: reconciliation.topology_reference,
        topology_digest: reconciliation.topology_digest.clone(),
        assignments: targets,
    })?;
    let expected =
        deployment_readiness_revision(&intent, &reconciliation.topology_digest, &resolved)?;
    if expected != reconciliation.policy_revision {
        return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
    }
    Ok(expected)
}

/// Unlocked installation locators are not authority. Acquire the shared
/// platform slug fences in lexical order, then re-read the exact locators.
/// Platform scope covers all tenant installations of each slug, matching
/// the installation mutation owner's platform-before-tenant protocol.
async fn lock_installation_slugs(
    tx: &DatabaseTransaction,
    ids: impl IntoIterator<Item = Uuid>,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let ids: BTreeSet<_> = ids.into_iter().collect();
    if ids.len() > 2 * MAX_TARGET_ASSIGNMENTS || ids.iter().any(Uuid::is_nil) {
        return Err(ModuleArtifactNodeReconciliationError::InvalidTopology);
    }
    let mut locators = BTreeMap::new();
    for id in ids {
        locators.insert(id, installation_slug(tx, id).await?);
    }
    let slugs: BTreeSet<_> = locators.values().cloned().collect();
    for slug in slugs {
        crate::installation::acquire_artifact_activation_lock(
            tx,
            &crate::ModuleInstallationScope::Platform,
            &slug,
        )
        .await
        .map_err(store_error)?;
    }
    for (id, slug) in locators {
        if installation_slug(tx, id).await? != slug {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
    }
    Ok(())
}

async fn installation_slug(
    tx: &DatabaseTransaction,
    id: Uuid,
) -> Result<String, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let row = tx
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT slug FROM module_artifact_installations WHERE installation_id = {}",
                backend.placeholder(1)
            ),
            vec![backend.uuid_value(id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleArtifactNodeReconciliationError::StaleReconciliation)?;
    let slug: String = row.try_get("", "slug").map_err(store_error)?;
    if !rustok_api::is_valid_module_slug(&slug) {
        return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
    }
    Ok(slug)
}

async fn desired_installation_ids(
    tx: &DatabaseTransaction,
    desired_id: Option<Uuid>,
) -> Result<BTreeSet<Uuid>, ModuleArtifactNodeReconciliationError> {
    let Some(desired_id) = desired_id else {
        return Ok(BTreeSet::new());
    };
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let rows = tx.query_all_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT DISTINCT installation_id FROM module_artifact_node_reconciliation_assignments WHERE reconciliation_id = {} LIMIT {}", backend.placeholder(1), MAX_TARGET_ASSIGNMENTS + 1),
        vec![backend.uuid_value(desired_id)],
    )).await.map_err(store_error)?;
    let ids = rows
        .iter()
        .map(|row| uuid_from_row(row, "installation_id", backend).map_err(store_error))
        .collect::<Result<BTreeSet<_>, _>>()?;
    if ids.is_empty() || ids.len() > MAX_TARGET_ASSIGNMENTS {
        return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
    }
    Ok(ids)
}

/// A desired head may change while waiting for slugs. Never follow a changed
/// head by acquiring more slugs while holding the reconciliation state lock.
async fn lock_desired_state_after_slugs(
    tx: &DatabaseTransaction,
) -> Result<ModuleDesiredObservedState, ModuleArtifactNodeReconciliationError> {
    lock_desired_state_with_installations(tx, std::iter::empty()).await
}

async fn lock_desired_state_with_installations(
    tx: &DatabaseTransaction,
    additional_ids: impl IntoIterator<Item = Uuid>,
) -> Result<ModuleDesiredObservedState, ModuleArtifactNodeReconciliationError> {
    let additional_ids: BTreeSet<_> = additional_ids.into_iter().collect();
    if additional_ids.len() > MAX_TARGET_ASSIGNMENTS {
        return Err(ModuleArtifactNodeReconciliationError::InvalidTopology);
    }
    // SQLite has no row locks. Reserve its writer before the locator read,
    // including the no-desired-head path; this is a no-op on the revision.
    if tx.get_database_backend() == sea_orm::DbBackend::Sqlite {
        let result = tx.execute_unprepared(
            "UPDATE module_artifact_node_reconciliation_state SET revision = revision WHERE state_id = 'current'",
        ).await.map_err(store_error)?;
        if result.rows_affected() != 1 {
            return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
        }
    }
    let observed = load_state(tx, false).await?;
    let ids = desired_installation_ids(tx, observed.desired_id).await?;
    lock_installation_slugs(tx, ids.union(&additional_ids).copied()).await?;
    let locked = load_state(tx, true).await?;
    if locked != observed || desired_installation_ids(tx, locked.desired_id).await? != ids {
        return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
    }
    Ok(locked)
}

async fn resolve_assignment_identities(
    connection: &impl ConnectionTrait,
    topology: &ModuleArtifactNodeTopologySnapshot,
    lock_rows: bool,
) -> Result<Vec<ResolvedAssignment>, ModuleArtifactNodeReconciliationError> {
    let mut resolved = Vec::with_capacity(topology.assignments.len());
    for target in &topology.assignments {
        resolved.push(ResolvedAssignment {
            target: target.clone(),
            identity: load_current_installation_identity(
                connection,
                target.installation_id,
                lock_rows,
            )
            .await?,
        });
    }
    Ok(resolved)
}

async fn load_current_installation_identity(
    connection: &impl ConnectionTrait,
    installation_id: Uuid,
    lock_row: bool,
) -> Result<InstallationIdentity, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    // Both rows are read-only evidence. SHARE blocks identity mutations but
    // allows the KEY SHARE locks taken by foreign-key inserts. Slug fences
    // have already been acquired by the calling reconciliation writer.
    let lock = if lock_row && backend == SupportedBackend::Postgres {
        " FOR SHARE OF installation, admission"
    } else {
        ""
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.scope_kind, installation.manifest_digest, installation.payload_digest, \
                        installation.payload_kind, admission.media_type AS payload_media_type, \
                        admission.revision AS admission_revision, \
                        installation.dependency_graph_revision, installation.dependency_graph_digest, \
                        installation.capability_grant_revision, installation.runtime_abi \
                 FROM module_artifact_installations installation \
                 JOIN module_artifact_admissions admission \
                   ON admission.installation_id = installation.installation_id \
                 WHERE installation.installation_id = {} \
                   AND admission.status IN ('admitted', 'installed', 'active') \
                   AND NOT EXISTS ( \
                       SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                       WHERE uninstall.installation_id = installation.installation_id \
                   ){lock}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(installation_id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleArtifactNodeReconciliationError::StaleReconciliation)?;
    let scope: String = row.try_get("", "scope_kind").map_err(store_error)?;
    let release_digest: String = row.try_get("", "manifest_digest").map_err(store_error)?;
    let payload_digest: String = row.try_get("", "payload_digest").map_err(store_error)?;
    let payload_kind = parse_payload_kind(
        &row.try_get::<String>("", "payload_kind")
            .map_err(store_error)?,
    )?;
    let payload_media_type: String = row.try_get("", "payload_media_type").map_err(store_error)?;
    let dependency_graph_digest: String = row
        .try_get("", "dependency_graph_digest")
        .map_err(store_error)?;
    let executor_abi: String = row.try_get("", "runtime_abi").map_err(store_error)?;
    if !valid_digest(&release_digest)
        || !valid_digest(&payload_digest)
        || !valid_text(&payload_media_type, MAX_PAYLOAD_MEDIA_TYPE_BYTES)
        || !valid_digest(&dependency_graph_digest)
        || !valid_text(&executor_abi, MAX_EXECUTOR_ABI_BYTES)
    {
        return Err(ModuleArtifactNodeReconciliationError::Store(
            "artifact installation identity is malformed".into(),
        ));
    }
    Ok(InstallationIdentity {
        installation_scope: ModuleArtifactNodeInstallationScope::parse(&scope)?,
        release_digest,
        payload_digest,
        payload_kind,
        payload_media_type,
        admission_revision: revision_from_row(&row, "admission_revision", false)?,
        dependency_graph_revision: revision_from_row(&row, "dependency_graph_revision", false)?,
        dependency_graph_digest,
        capability_grant_revision: revision_from_row(&row, "capability_grant_revision", false)?,
        executor_abi,
    })
}

/// A stale assignment may be replaced only on positive identity mismatch
/// or proven absence under complete visibility. The slug/state fences are
/// already held. A store or decoding error is not a cancellation decision.
async fn inflight_installation_identity_is_stale(
    tx: &DatabaseTransaction,
    reconciliation: &ModuleArtifactNodeReconciliation,
) -> Result<bool, ModuleArtifactNodeReconciliationError> {
    let mut stale = false;
    for assignment in &reconciliation.assignments {
        match load_current_installation_identity(tx, assignment.installation_id, true).await {
            Ok(identity) => stale |= !identity.matches_assignment(assignment),
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation) => {
                ensure_missing_installation_visibility(tx).await?;
                stale = true;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(stale)
}

async fn ensure_missing_installation_visibility(
    tx: &DatabaseTransaction,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    if backend == SupportedBackend::Postgres {
        // The relation references retain AccessShare locks through commit;
        // a policy-filtered absence cannot establish lost owner authority.
        let row = tx.query_one_raw(Statement::from_string(backend.db_backend(),
            "SELECT NOT (row_security_active('module_artifact_installations'::regclass)
                        OR row_security_active('module_artifact_admissions'::regclass)
                        OR row_security_active('module_artifact_uninstall_operations'::regclass)) AS complete
             FROM (SELECT count(*) FROM module_artifact_installations WHERE FALSE) i
             CROSS JOIN (SELECT count(*) FROM module_artifact_admissions WHERE FALSE) a
             CROSS JOIN (SELECT count(*) FROM module_artifact_uninstall_operations WHERE FALSE) u".to_string()))
            .await.map_err(store_error)?.ok_or_else(|| store_error("artifact installation visibility query returned no row"))?;
        if !backend
            .bool_from_row(&row, "complete")
            .map_err(store_error)?
        {
            return Err(store_error(
                "reconciliation replacement requires complete visibility to prove a missing installation identity",
            ));
        }
    }
    Ok(())
}

fn next_state_revision(revision: u64) -> Result<u64, ModuleArtifactNodeReconciliationError> {
    revision
        .checked_add(1)
        .filter(|value| *value <= i64::MAX as u64)
        .ok_or(ModuleArtifactNodeReconciliationError::RevisionOverflow)
}

/// The singleton writer fence serializes allocation. Nullable heads are not
/// the sequence authority; retain and advance durable history instead.
async fn next_reconciliation_revision(
    tx: &DatabaseTransaction,
) -> Result<u64, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let visibility = match backend {
        SupportedBackend::Postgres => {
            "NOT row_security_active('module_artifact_node_reconciliations'::regclass)"
        }
        SupportedBackend::Sqlite => "TRUE",
    };
    let row = tx.query_one_raw(Statement::from_string(backend.db_backend(),
        format!("SELECT COALESCE(MAX(reconciliation_revision), 0) AS latest, {visibility} AS complete FROM module_artifact_node_reconciliations")))
        .await.map_err(store_error)?.ok_or_else(|| store_error("reconciliation revision query returned no row"))?;
    if !backend
        .bool_from_row(&row, "complete")
        .map_err(store_error)?
    {
        return Err(store_error(
            "reconciliation sequence requires complete owner history",
        ));
    }
    next_state_revision(revision_from_row(&row, "latest", true)?)
}

async fn insert_reconciliation(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
    predecessor_reconciliation_id: Option<Uuid>,
    reconciliation_revision: u64,
    topology: &ModuleArtifactNodeTopologySnapshot,
    command: &ModuleArtifactNodeReconciliationRequest,
    readiness_revision: &str,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_node_reconciliations \
                 (reconciliation_id, predecessor_reconciliation_id, reconciliation_revision, \
                  topology_reference, topology_digest, policy_revision, target_assignment_count, \
                  status, requested_by, requested_at, status_changed_at, deployment_intent_revision) \
                 VALUES ({}, {}, {}, {}, {}, {}, {}, 'preparing', {}, {}, {}, {})",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.placeholder(6),
                backend.placeholder(7),
                backend.placeholder(8),
                backend.now_sql(),
                backend.now_sql(),
                backend.placeholder(9),
            ),
            vec![
                backend.uuid_value(reconciliation_id),
                backend.optional_uuid_value(predecessor_reconciliation_id),
                revision_value(reconciliation_revision)?,
                topology.topology_reference.clone().into(),
                topology.topology_digest.clone().into(),
                readiness_revision.to_owned().into(),
                i64::try_from(topology.assignments.len())
                    .map_err(|_| ModuleArtifactNodeReconciliationError::InvalidTopology)?
                    .into(),
                backend.uuid_value(command.context.actor_id),
                command.policy_revision.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    Ok(())
}

async fn insert_assignments(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
    policy_revision: &str,
    assignments: &[ResolvedAssignment],
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    for (ordinal, assignment) in assignments.iter().enumerate() {
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_node_reconciliation_assignments \
                     (reconciliation_id, node_id, installation_id, installation_scope, \
                      release_digest, payload_digest, payload_kind, payload_media_type, admission_revision, dependency_graph_revision, \
                      dependency_graph_digest, capability_grant_revision, executor_abi, policy_revision, \
                      ordinal, observation_revision, phase) \
                     VALUES ({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}, 0, 'pending')",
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
                ),
                vec![
                    backend.uuid_value(reconciliation_id),
                    backend.uuid_value(assignment.target.node_id),
                    backend.uuid_value(assignment.target.installation_id),
                    assignment.identity.installation_scope.as_str().into(),
                    assignment.identity.release_digest.clone().into(),
                    assignment.identity.payload_digest.clone().into(),
                    assignment.identity.payload_kind.as_str().into(),
                    assignment.identity.payload_media_type.clone().into(),
                    revision_value(assignment.identity.admission_revision)?,
                    revision_value(assignment.identity.dependency_graph_revision)?,
                    assignment.identity.dependency_graph_digest.clone().into(),
                    revision_value(assignment.identity.capability_grant_revision)?,
                    assignment.identity.executor_abi.clone().into(),
                    policy_revision.to_owned().into(),
                    i64::try_from(ordinal)
                        .map_err(|_| ModuleArtifactNodeReconciliationError::InvalidTopology)?
                        .into(),
                ],
            ))
            .await
            .map_err(store_error)?;
    }
    Ok(())
}

async fn validate_reconciliation_installation_identities(
    transaction: &DatabaseTransaction,
    reconciliation: &ModuleArtifactNodeReconciliation,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    for assignment in &reconciliation.assignments {
        validate_current_assignment_identity(transaction, assignment, true).await?;
    }
    Ok(())
}

async fn validate_current_assignment_identity(
    connection: &impl ConnectionTrait,
    assignment: &ModuleArtifactNodeAssignment,
    lock_row: bool,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let current =
        load_current_installation_identity(connection, assignment.installation_id, lock_row)
            .await?;
    if !current.matches_assignment(assignment) {
        return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
    }
    Ok(())
}

fn reconciliation_matches_identities(
    reconciliation: &ModuleArtifactNodeReconciliation,
    assignments: &[ResolvedAssignment],
) -> bool {
    reconciliation.assignments.len() == assignments.len()
        && reconciliation
            .assignments
            .iter()
            .zip(assignments)
            .all(|(stored, current)| {
                stored.node_id == current.target.node_id
                    && stored.installation_id == current.target.installation_id
                    && current.identity.matches_assignment(stored)
            })
}

async fn update_assignment(
    transaction: &DatabaseTransaction,
    command: &ModuleArtifactNodeAssignmentReport,
    settled_phase: ModuleReconciliationPhase,
    observation_revision: u64,
    report_digest: &str,
    now: &DateTime<Utc>,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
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
                "UPDATE module_artifact_node_reconciliation_assignments \
                 SET observation_revision = {}, phase = {}, observed_installation_scope = {}, \
                     observed_release_digest = {}, observed_payload_digest = {}, \
                     observed_payload_kind = {}, observed_payload_media_type = {}, \
                     observed_admission_revision = {}, observed_dependency_graph_revision = {}, \
                     observed_dependency_graph_digest = {}, observed_capability_grant_revision = {}, \
                     observed_executor_abi = {}, observed_policy_revision = {}, \
                     health_evidence_reference = {}, health_evidence_digest = {}, \
                     failure_code = {}, failure_detail = {}, reported_by = {}, last_report_digest = {}, \
                     first_reported_at = COALESCE(first_reported_at, {}), last_reported_at = {}, \
                     active_claim_id = NULL, claimed_by_agent = NULL, claim_expires_at = NULL \
                 WHERE reconciliation_id = {} AND node_id = {} AND installation_id = {} \
                   AND observation_revision = {} AND active_claim_id = {} \
                   AND claimed_by_agent = {} AND {} AND claim_expires_at > {}",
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
                backend.placeholder(24),
                backend.placeholder(25),
                backend.placeholder(26),
                backend.placeholder(27),
                assignment_lease_timestamp_is_canonical_sql(backend),
                backend.lease_now_sql(),
            ),
            vec![
                revision_value(observation_revision)?,
                settled_phase.as_str().into(),
                command.installation_scope.as_str().into(),
                command.release_digest.clone().into(),
                command.payload_digest.clone().into(),
                command.payload_kind.as_str().into(),
                command.payload_media_type.clone().into(),
                revision_value(command.admission_revision)?,
                revision_value(command.dependency_graph_revision)?,
                command.dependency_graph_digest.clone().into(),
                revision_value(command.capability_grant_revision)?,
                command.executor_abi.clone().into(),
                command.policy_revision.clone().into(),
                health_reference.into(),
                health_digest.into(),
                failure_code.into(),
                failure_detail.into(),
                command.agent_id.clone().into(),
                report_digest.to_owned().into(),
                backend.datetime_value(*now),
                backend.datetime_value(*now),
                backend.uuid_value(command.reconciliation_id),
                backend.uuid_value(command.node_id),
                backend.uuid_value(command.installation_id),
                revision_value(command.expected_observation_revision)?,
                backend.uuid_value(command.claim_id),
                command.agent_id.clone().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    Ok(())
}

async fn load_phase_counts(
    connection: &impl ConnectionTrait,
    reconciliation_id: Uuid,
) -> Result<PhaseCounts, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let rows = connection
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT phase, COUNT(*) AS count \
                 FROM module_artifact_node_reconciliation_assignments \
                 WHERE reconciliation_id = {} GROUP BY phase",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(reconciliation_id)],
        ))
        .await
        .map_err(store_error)?;
    let mut counts = PhaseCounts::default();
    for row in rows {
        let phase = parse_phase(&row.try_get::<String>("", "phase").map_err(store_error)?)?;
        let count: i64 = row.try_get("", "count").map_err(store_error)?;
        let count = usize::try_from(count).map_err(|_| {
            ModuleArtifactNodeReconciliationError::Store(
                "artifact node assignment count is invalid".to_string(),
            )
        })?;
        match phase {
            ModuleReconciliationPhase::Prepared => counts.prepared = count,
            ModuleReconciliationPhase::Healthy => counts.healthy = count,
            ModuleReconciliationPhase::Pending
            | ModuleReconciliationPhase::Active
            | ModuleReconciliationPhase::Failed => {}
        }
    }
    Ok(counts)
}

async fn activate_healthy_assignments(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_node_reconciliation_assignments \
                 SET phase = 'active' \
                 WHERE reconciliation_id = {} AND phase = 'healthy'",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(reconciliation_id)],
        ))
        .await
        .map_err(store_error)?;
    Ok(())
}

async fn update_reconciliation_status(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
    expected_status: ModuleArtifactNodeReconciliationStatus,
    next_status: ModuleArtifactNodeReconciliationStatus,
    failure: Option<&ModuleReconciliationFailure>,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let (converged_at, failed_at) = match next_status {
        ModuleArtifactNodeReconciliationStatus::Converged => {
            (backend.now_sql().to_string(), "NULL".to_string())
        }
        ModuleArtifactNodeReconciliationStatus::Failed
        | ModuleArtifactNodeReconciliationStatus::Degraded => {
            ("NULL".to_string(), backend.now_sql().to_string())
        }
        _ => ("NULL".to_string(), "NULL".to_string()),
    };
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_node_reconciliations \
                 SET status = {}, status_changed_at = {}, converged_at = {converged_at}, \
                     failed_at = {failed_at}, failure_code = {}, failure_detail = {} \
                 WHERE reconciliation_id = {} AND status = {}",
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
                backend.uuid_value(reconciliation_id),
                expected_status.as_str().into(),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
    }
    Ok(())
}

async fn supersede_reconciliation(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_node_reconciliations \
                 SET status = 'superseded', status_changed_at = {} \
                 WHERE reconciliation_id = {} AND status = 'converged'",
                backend.now_sql(),
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(reconciliation_id)],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleArtifactNodeReconciliationError::StaleReconciliation);
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum StateLock {
    None,
    Shared,
    Exclusive,
}

async fn load_state<C: ConnectionTrait>(
    connection: &C,
    lock_row: bool,
) -> Result<ModuleDesiredObservedState, ModuleArtifactNodeReconciliationError> {
    load_state_with_lock(
        connection,
        if lock_row {
            StateLock::Exclusive
        } else {
            StateLock::None
        },
    )
    .await
}

async fn load_state_with_lock<C: ConnectionTrait>(
    connection: &C,
    lock_row: StateLock,
) -> Result<ModuleDesiredObservedState, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let lock = match (backend, lock_row) {
        (SupportedBackend::Postgres, StateLock::Shared) => " FOR SHARE",
        (SupportedBackend::Postgres, StateLock::Exclusive) => " FOR UPDATE",
        _ => "",
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT revision, desired_reconciliation_id, observed_reconciliation_id \
                 FROM module_artifact_node_reconciliation_state \
                 WHERE state_id = {}{lock}",
                backend.placeholder(1),
            ),
            vec![RECONCILIATION_STATE_ID.into()],
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| {
            ModuleArtifactNodeReconciliationError::Store(
                "artifact node reconciliation state is unavailable".to_string(),
            )
        })?;
    Ok(ModuleDesiredObservedState {
        revision: revision_from_row(&row, "revision", true)?,
        desired_id: optional_uuid_from_row(&row, "desired_reconciliation_id", backend)?,
        observed_id: optional_uuid_from_row(&row, "observed_reconciliation_id", backend)?,
    })
}

async fn advance_state(
    transaction: &DatabaseTransaction,
    expected_revision: u64,
    next_revision: u64,
    desired_reconciliation_id: Option<Uuid>,
    observed_reconciliation_id: Option<Uuid>,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_node_reconciliation_state \
                 SET revision = {}, desired_reconciliation_id = {}, observed_reconciliation_id = {}, \
                     updated_at = {} \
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
                backend.optional_uuid_value(desired_reconciliation_id),
                backend.optional_uuid_value(observed_reconciliation_id),
                RECONCILIATION_STATE_ID.into(),
                revision_value(expected_revision)?,
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        let current = load_state(transaction, false).await?;
        return Err(ModuleArtifactNodeReconciliationError::RevisionConflict {
            expected: expected_revision,
            current: current.revision,
        });
    }
    Ok(())
}

async fn load_reconciliation<C: ConnectionTrait>(
    connection: &C,
    reconciliation_id: Uuid,
    lock_row: bool,
) -> Result<ModuleArtifactNodeReconciliation, ModuleArtifactNodeReconciliationError> {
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
                "SELECT reconciliation_id, predecessor_reconciliation_id, reconciliation_revision, \
                        topology_reference, topology_digest, policy_revision, target_assignment_count, \
                        status, requested_by, failure_code, failure_detail \
                 FROM module_artifact_node_reconciliations \
                 WHERE reconciliation_id = {}{lock}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(reconciliation_id)],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleArtifactNodeReconciliationError::ReconciliationNotFound)?;
    let assignment_rows = connection
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT node_id, installation_id, installation_scope, release_digest, payload_digest, \
                        payload_kind, payload_media_type, \
                        admission_revision, dependency_graph_revision, dependency_graph_digest, \
                        capability_grant_revision, executor_abi, policy_revision, ordinal, \
                        observation_revision, phase, observed_installation_scope, observed_release_digest, \
                        observed_payload_digest, observed_payload_kind, observed_payload_media_type, \
                        observed_admission_revision, \
                        observed_dependency_graph_revision, observed_dependency_graph_digest, \
                        observed_capability_grant_revision, observed_executor_abi, observed_policy_revision, \
                        health_evidence_reference, health_evidence_digest, \
                        failure_code, failure_detail, reported_by, last_report_digest, \
                        active_claim_id, claimed_by_agent, claim_expires_at \
                 FROM module_artifact_node_reconciliation_assignments \
                 WHERE reconciliation_id = {} ORDER BY ordinal",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(reconciliation_id)],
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
        ModuleArtifactNodeReconciliationError::Store(
            "artifact node target-assignment count is invalid".to_string(),
        )
    })?;
    if usize::from(target_assignment_count) != assignments.len() {
        return Err(ModuleArtifactNodeReconciliationError::Store(
            "artifact node reconciliation topology is incomplete".to_string(),
        ));
    }
    let failure = failure_from_row(&row, "artifact node reconciliation")?;
    Ok(ModuleArtifactNodeReconciliation {
        reconciliation_id: uuid_from_row(&row, "reconciliation_id", backend)
            .map_err(store_error)?,
        predecessor_reconciliation_id: optional_uuid_from_row(
            &row,
            "predecessor_reconciliation_id",
            backend,
        )?,
        reconciliation_revision: revision_from_row(&row, "reconciliation_revision", false)?,
        topology_reference: row.try_get("", "topology_reference").map_err(store_error)?,
        topology_digest: row.try_get("", "topology_digest").map_err(store_error)?,
        policy_revision: row.try_get("", "policy_revision").map_err(store_error)?,
        target_assignment_count,
        status: ModuleArtifactNodeReconciliationStatus::parse(
            &row.try_get::<String>("", "status").map_err(store_error)?,
        )?,
        requested_by: uuid_from_row(&row, "requested_by", backend).map_err(store_error)?,
        failure,
        assignments,
    })
}

async fn load_assignment<C: ConnectionTrait>(
    connection: &C,
    reconciliation_id: Uuid,
    node_id: Uuid,
    installation_id: Uuid,
    lock_row: bool,
) -> Result<ModuleArtifactNodeAssignment, ModuleArtifactNodeReconciliationError> {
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
                "SELECT node_id, installation_id, installation_scope, release_digest, payload_digest, \
                        payload_kind, payload_media_type, \
                        admission_revision, dependency_graph_revision, dependency_graph_digest, \
                        capability_grant_revision, executor_abi, policy_revision, ordinal, \
                        observation_revision, phase, observed_installation_scope, observed_release_digest, \
                        observed_payload_digest, observed_payload_kind, observed_payload_media_type, \
                        observed_admission_revision, \
                        observed_dependency_graph_revision, observed_dependency_graph_digest, \
                        observed_capability_grant_revision, observed_executor_abi, observed_policy_revision, \
                        health_evidence_reference, health_evidence_digest, \
                        failure_code, failure_detail, reported_by, last_report_digest, \
                        active_claim_id, claimed_by_agent, claim_expires_at \
                 FROM module_artifact_node_reconciliation_assignments \
                 WHERE reconciliation_id = {} AND node_id = {} AND installation_id = {}{lock}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
            ),
            vec![
                backend.uuid_value(reconciliation_id),
                backend.uuid_value(node_id),
                backend.uuid_value(installation_id),
            ],
        ))
        .await
        .map_err(store_error)?
        .ok_or(ModuleArtifactNodeReconciliationError::AssignmentNotFound)?;
    assignment_from_row(&row, backend)
}

// Lease predicates use a shared DB wall clock. Variable-precision SQLite
// timestamps written by older owners do not sort safely against our fixed
// millisecond clock and must be reconciled rather than silently reused.
fn assignment_lease_timestamp_is_canonical_sql(backend: SupportedBackend) -> &'static str {
    match backend {
        SupportedBackend::Postgres => "TRUE",
        SupportedBackend::Sqlite => {
            "strftime('%Y-%m-%dT%H:%M:%f+00:00', claim_expires_at) = claim_expires_at"
        }
    }
}

fn next_assignment_expiry(
    now: DateTime<Utc>,
) -> Result<DateTime<Utc>, ModuleArtifactNodeReconciliationError> {
    now.checked_add_signed(chrono::Duration::seconds(
        MODULE_ARTIFACT_NODE_ASSIGNMENT_LEASE_SECONDS,
    ))
    .ok_or(ModuleArtifactNodeReconciliationError::LeaseOverflow)
}

async fn ensure_assignment_lease_live(
    transaction: &DatabaseTransaction,
    expires_at: DateTime<Utc>,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    if assignment_lease_database_now(transaction).await? >= expires_at {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    Ok(())
}

async fn verify_claim_settlement(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
    expected: &ModuleArtifactNodeAssignment,
    payload_generation_id: Option<Uuid>,
) -> Result<DateTime<Utc>, ModuleArtifactNodeReconciliationError> {
    let persisted = load_assignment(
        transaction,
        reconciliation_id,
        expected.node_id,
        expected.installation_id,
        true,
    )
    .await?;
    if persisted != *expected {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    validate_current_assignment_identity(transaction, &persisted, true).await?;
    let claim_id = persisted
        .active_claim_id
        .ok_or(ModuleArtifactNodeReconciliationError::ClaimConflict)?;
    if claim_payload_generation(transaction, reconciliation_id, claim_id).await?
        != payload_generation_id
    {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    let expires_at = persisted
        .claim_expires_at
        .ok_or(ModuleArtifactNodeReconciliationError::ClaimConflict)?;
    let issued_at = assignment_lease_database_now(transaction).await?;
    if assignment_lease_window(issued_at, expires_at).is_none() {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    Ok(issued_at)
}

/// The issue sample is not a new grant: replay exposes only the remaining
/// bounded lifetime. Reject a clock regression that would inflate that window.
fn assignment_lease_window(
    issued_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Option<std::time::Duration> {
    expires_at
        .signed_duration_since(issued_at)
        .to_std()
        .ok()
        .filter(|window| {
            !window.is_zero()
                && *window
                    <= std::time::Duration::from_secs(
                        MODULE_ARTIFACT_NODE_ASSIGNMENT_LEASE_SECONDS as u64,
                    )
        })
}

async fn assignment_lease_database_now(
    transaction: &DatabaseTransaction,
) -> Result<DateTime<Utc>, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let row = transaction
        .query_one_raw(Statement::from_string(
            backend.db_backend(),
            format!("SELECT {} AS lease_now", backend.lease_now_sql()),
        ))
        .await
        .map_err(store_error)?
        .ok_or_else(|| {
            ModuleArtifactNodeReconciliationError::Store(
                "database lease clock returned no row".to_string(),
            )
        })?;
    backend
        .datetime_from_row(&row, "lease_now")
        .map_err(store_error)
}

/// Resolve only the owner ledger, never an object-store listing. Retired
/// generation history forbids silently reverting to the legacy digest key.
async fn current_payload_generation(
    transaction: &DatabaseTransaction,
    digest: &str,
) -> Result<Option<Uuid>, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let rows = transaction
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT generation_id, storage_key, state FROM module_artifact_blob_generations
             WHERE digest={} AND state IN ('published','retired')
             ORDER BY CASE WHEN state='published' THEN 0 ELSE 1 END LIMIT 1",
                backend.placeholder(1),
            ),
            vec![digest.into()],
        ))
        .await
        .map_err(store_error)?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    if row.try_get::<String>("", "state").map_err(store_error)? != "published" {
        return Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable);
    }
    let id = backend
        .uuid_from_row(row, "generation_id")
        .map_err(store_error)?;
    let key: String = row.try_get("", "storage_key").map_err(store_error)?;
    if id.is_nil() || key != format!("module-artifact/objects/platform/generations/{id}") {
        return Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable);
    }
    Ok(Some(id))
}

async fn bind_claim_payload(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
    claim_id: Uuid,
    assignment: &ModuleArtifactNodeAssignment,
) -> Result<Option<Uuid>, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let generation = current_payload_generation(transaction, &assignment.payload_digest).await?;
    let inserted = transaction.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "INSERT INTO module_artifact_node_claim_payloads
             (claim_id,reconciliation_id,node_id,installation_id,release_digest,payload_digest,generation_id)
             VALUES ({},{},{},{},{},{},{})",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
            backend.placeholder(4), backend.placeholder(5), backend.placeholder(6), backend.placeholder(7),
        ),
        vec![backend.uuid_value(claim_id), backend.uuid_value(reconciliation_id),
             backend.uuid_value(assignment.node_id), backend.uuid_value(assignment.installation_id),
             assignment.release_digest.clone().into(), assignment.payload_digest.clone().into(),
             backend.optional_uuid_value(generation)],
    )).await.map_err(store_error)?;
    if inserted.rows_affected() != 1 {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    Ok(generation)
}

/// The assignment row is already locked by the owner claim/report/heartbeat
/// path. Do not select another generation on replay of an existing claim.
async fn claim_payload_generation(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
    claim_id: Uuid,
) -> Result<Option<Uuid>, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let rows = transaction.query_all_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT binding.payload_digest,binding.generation_id
             FROM module_artifact_node_claim_payloads binding
             JOIN module_artifact_node_reconciliation_assignments assignment
               ON assignment.reconciliation_id=binding.reconciliation_id
              AND assignment.node_id=binding.node_id AND assignment.installation_id=binding.installation_id
              AND assignment.active_claim_id=binding.claim_id
              AND assignment.release_digest=binding.release_digest
              AND assignment.payload_digest=binding.payload_digest
             WHERE binding.reconciliation_id={} AND binding.claim_id={} LIMIT 2",
            backend.placeholder(1), backend.placeholder(2),
        ),
        vec![backend.uuid_value(reconciliation_id),backend.uuid_value(claim_id)],
    )).await.map_err(store_error)?;
    if rows.len() != 1 {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    let digest: String = rows[0].try_get("", "payload_digest").map_err(store_error)?;
    let bound = backend
        .optional_uuid_from_row(&rows[0], "generation_id")
        .map_err(store_error)?;
    if current_payload_generation(transaction, &digest).await? != bound {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    Ok(bound)
}

fn replayable_assignment_claim(
    assignment: &ModuleArtifactNodeAssignment,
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

async fn load_next_assignment_for_node(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
    node_id: Uuid,
    agent_id: &str,
    now: &DateTime<Utc>,
) -> Result<Option<ModuleArtifactNodeAssignment>, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE SKIP LOCKED"
    } else {
        ""
    };
    let canonical = assignment_lease_timestamp_is_canonical_sql(backend);
    let row = transaction.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT node_id, installation_id, installation_scope, release_digest, payload_digest, \
                    payload_kind, payload_media_type, admission_revision, dependency_graph_revision, dependency_graph_digest, \
                    capability_grant_revision, executor_abi, policy_revision, ordinal, observation_revision, phase, \
                    observed_installation_scope, observed_release_digest, observed_payload_digest, observed_payload_kind, \
                    observed_payload_media_type, observed_admission_revision, observed_dependency_graph_revision, \
                    observed_dependency_graph_digest, observed_capability_grant_revision, observed_executor_abi, \
                    observed_policy_revision, health_evidence_reference, health_evidence_digest, failure_code, \
                    failure_detail, reported_by, last_report_digest, active_claim_id, claimed_by_agent, claim_expires_at \
             FROM module_artifact_node_reconciliation_assignments \
             WHERE reconciliation_id = {} AND node_id = {} AND phase IN ('pending', 'prepared', 'healthy', 'active') \
               AND (active_claim_id IS NULL OR ({canonical} AND (claim_expires_at <= {} \
                    OR (claimed_by_agent = {} AND claim_expires_at > {})))) \
             ORDER BY CASE WHEN phase IN ('pending', 'prepared') THEN 0 ELSE 1 END,
                      CASE WHEN claimed_by_agent = {} AND claim_expires_at > {} THEN 0 ELSE 1 END,
                      CASE WHEN phase IN ('healthy', 'active') THEN last_reported_at ELSE NULL END,
                      CASE WHEN phase IN ('healthy', 'active') THEN observation_revision ELSE 0 END, ordinal \
             LIMIT 1{lock}",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
            backend.placeholder(4), backend.placeholder(5), backend.placeholder(6), backend.placeholder(7),
        ),
        vec![backend.uuid_value(reconciliation_id), backend.uuid_value(node_id), backend.datetime_value(*now),
            agent_id.to_owned().into(), backend.datetime_value(*now), agent_id.to_owned().into(), backend.datetime_value(*now)],
    )).await.map_err(store_error)?;
    row.map(|row| assignment_from_row(&row, backend))
        .transpose()
}

async fn claim_assignment(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
    assignment: &ModuleArtifactNodeAssignment,
    claim_id: Uuid,
    agent_id: &str,
) -> Result<DateTime<Utc>, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let canonical = assignment_lease_timestamp_is_canonical_sql(backend);
    let expiry = next_assignment_expiry(assignment_lease_database_now(transaction).await?)?;
    let updated = transaction.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("UPDATE module_artifact_node_reconciliation_assignments \
                 SET active_claim_id = {}, claimed_by_agent = {}, claim_expires_at = {} \
                 WHERE reconciliation_id = {} AND node_id = {} AND installation_id = {} \
                   AND phase IN ('pending', 'prepared', 'healthy', 'active') AND observation_revision = {} \
                   AND (active_claim_id IS NULL OR ({canonical} AND claim_expires_at <= {}))",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3),
            backend.placeholder(4), backend.placeholder(5), backend.placeholder(6), backend.placeholder(7),
            backend.lease_now_sql()),
        vec![backend.uuid_value(claim_id), agent_id.to_owned().into(), backend.datetime_value(expiry), backend.uuid_value(reconciliation_id),
            backend.uuid_value(assignment.node_id), backend.uuid_value(assignment.installation_id),
            revision_value(assignment.observation_revision)?],
    )).await.map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    if read_exact_claim_expiry(transaction, reconciliation_id, claim_id, agent_id).await? != expiry
    {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    ensure_assignment_lease_live(transaction, expiry).await?;
    Ok(expiry)
}

async fn read_exact_claim_expiry(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
    claim_id: Uuid,
    agent_id: &str,
) -> Result<DateTime<Utc>, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let rows = transaction.query_all_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT claim_expires_at FROM module_artifact_node_reconciliation_assignments \
                 WHERE reconciliation_id = {} AND active_claim_id = {} AND claimed_by_agent = {} LIMIT 2",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)),
        vec![backend.uuid_value(reconciliation_id), backend.uuid_value(claim_id), agent_id.to_owned().into()],
    )).await.map_err(store_error)?;
    if rows.len() != 1 {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    backend
        .datetime_from_row(&rows[0], "claim_expires_at")
        .map_err(store_error)
}

async fn heartbeat_assignment(
    transaction: &DatabaseTransaction,
    reconciliation_id: Uuid,
    command: &ModuleArtifactNodeAssignmentHeartbeatCommand,
) -> Result<(DateTime<Utc>, DateTime<Utc>), ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let lock = if backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let canonical = assignment_lease_timestamp_is_canonical_sql(backend);
    // The update clock is evaluated only after the exact claim row is locked.
    let rows = transaction.query_all_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT claim_expires_at FROM module_artifact_node_reconciliation_assignments \
                 WHERE reconciliation_id = {} AND active_claim_id = {} AND claimed_by_agent = {} LIMIT 2{lock}",
            backend.placeholder(1), backend.placeholder(2), backend.placeholder(3)),
        vec![backend.uuid_value(reconciliation_id), backend.uuid_value(command.claim_id), command.agent_id.clone().into()],
    )).await.map_err(store_error)?;
    if rows.len() != 1 {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    let previous_expiry = backend
        .datetime_from_row(&rows[0], "claim_expires_at")
        .map_err(store_error)?;
    let now = assignment_lease_database_now(transaction).await?;
    if previous_expiry <= now {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    let expiry = previous_expiry.max(next_assignment_expiry(now)?);
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_node_reconciliation_assignments SET claim_expires_at = {} \
                 WHERE reconciliation_id = {} AND active_claim_id = {} AND claimed_by_agent = {} \
                   AND {canonical} AND claim_expires_at = {} AND claim_expires_at > {}",
                backend.placeholder(1),
                backend.placeholder(2),
                backend.placeholder(3),
                backend.placeholder(4),
                backend.placeholder(5),
                backend.lease_now_sql()
            ),
            vec![
                backend.datetime_value(expiry),
                backend.uuid_value(reconciliation_id),
                backend.uuid_value(command.claim_id),
                command.agent_id.clone().into(),
                backend.datetime_value(previous_expiry),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    if read_exact_claim_expiry(
        transaction,
        reconciliation_id,
        command.claim_id,
        &command.agent_id,
    )
    .await?
        != expiry
    {
        return Err(ModuleArtifactNodeReconciliationError::ClaimConflict);
    }
    ensure_assignment_lease_live(transaction, previous_expiry).await?;
    Ok((previous_expiry, expiry))
}

fn assignment_from_row(
    row: &QueryResult,
    backend: SupportedBackend,
) -> Result<ModuleArtifactNodeAssignment, ModuleArtifactNodeReconciliationError> {
    let ordinal = backend.int4_from_row(row, "ordinal").map_err(store_error)?;
    let health_evidence = evidence_from_row(row)?;
    let failure = failure_from_row(row, "artifact node assignment")?;
    let assignment = ModuleArtifactNodeAssignment {
        node_id: uuid_from_row(row, "node_id", backend).map_err(store_error)?,
        installation_id: uuid_from_row(row, "installation_id", backend).map_err(store_error)?,
        installation_scope: ModuleArtifactNodeInstallationScope::parse(
            &row.try_get::<String>("", "installation_scope")
                .map_err(store_error)?,
        )?,
        release_digest: row.try_get("", "release_digest").map_err(store_error)?,
        payload_digest: row.try_get("", "payload_digest").map_err(store_error)?,
        payload_kind: parse_payload_kind(
            &row.try_get::<String>("", "payload_kind")
                .map_err(store_error)?,
        )?,
        payload_media_type: row.try_get("", "payload_media_type").map_err(store_error)?,
        admission_revision: revision_from_row(row, "admission_revision", false)?,
        dependency_graph_revision: revision_from_row(row, "dependency_graph_revision", false)?,
        dependency_graph_digest: row
            .try_get("", "dependency_graph_digest")
            .map_err(store_error)?,
        capability_grant_revision: revision_from_row(row, "capability_grant_revision", false)?,
        executor_abi: row.try_get("", "executor_abi").map_err(store_error)?,
        policy_revision: row.try_get("", "policy_revision").map_err(store_error)?,
        ordinal: u16::try_from(ordinal).map_err(|_| {
            ModuleArtifactNodeReconciliationError::Store(
                "artifact node assignment ordinal is invalid".to_string(),
            )
        })?,
        observation_revision: revision_from_row(row, "observation_revision", true)?,
        phase: parse_phase(&row.try_get::<String>("", "phase").map_err(store_error)?)?,
        health_evidence,
        failure,
        reported_by: row.try_get("", "reported_by").map_err(store_error)?,
        last_report_digest: row.try_get("", "last_report_digest").map_err(store_error)?,
        active_claim_id: optional_uuid_from_row(row, "active_claim_id", backend)?,
        claimed_by_agent: row.try_get("", "claimed_by_agent").map_err(store_error)?,
        claim_expires_at: backend
            .optional_datetime_from_row(row, "claim_expires_at")
            .map_err(store_error)?,
    };
    if !valid_text(&assignment.payload_media_type, MAX_PAYLOAD_MEDIA_TYPE_BYTES) {
        return Err(ModuleArtifactNodeReconciliationError::Store(
            "artifact node assignment payload media type is invalid".to_string(),
        ));
    }
    validate_observed_assignment_identity(row, &assignment)?;
    Ok(assignment)
}

fn evidence_from_row(
    row: &QueryResult,
) -> Result<Option<ModuleReconciliationEvidence>, ModuleArtifactNodeReconciliationError> {
    let reference: Option<String> = row
        .try_get("", "health_evidence_reference")
        .map_err(store_error)?;
    let digest: Option<String> = row
        .try_get("", "health_evidence_digest")
        .map_err(store_error)?;
    match (reference, digest) {
        (Some(reference), Some(digest)) => {
            Ok(Some(ModuleReconciliationEvidence { reference, digest }))
        }
        (None, None) => Ok(None),
        _ => Err(ModuleArtifactNodeReconciliationError::Store(
            "artifact node health evidence is incomplete".to_string(),
        )),
    }
}

fn validate_observed_assignment_identity(
    row: &QueryResult,
    assignment: &ModuleArtifactNodeAssignment,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let scope: Option<String> = row
        .try_get("", "observed_installation_scope")
        .map_err(store_error)?;
    let release_digest: Option<String> = row
        .try_get("", "observed_release_digest")
        .map_err(store_error)?;
    let payload_digest: Option<String> = row
        .try_get("", "observed_payload_digest")
        .map_err(store_error)?;
    let payload_kind: Option<String> = row
        .try_get("", "observed_payload_kind")
        .map_err(store_error)?;
    let payload_media_type: Option<String> = row
        .try_get("", "observed_payload_media_type")
        .map_err(store_error)?;
    let admission_revision = optional_revision_from_row(row, "observed_admission_revision")?;
    let dependency_graph_revision =
        optional_revision_from_row(row, "observed_dependency_graph_revision")?;
    let dependency_graph_digest: Option<String> = row
        .try_get("", "observed_dependency_graph_digest")
        .map_err(store_error)?;
    let capability_grant_revision =
        optional_revision_from_row(row, "observed_capability_grant_revision")?;
    let executor_abi: Option<String> = row
        .try_get("", "observed_executor_abi")
        .map_err(store_error)?;
    let policy_revision: Option<String> = row
        .try_get("", "observed_policy_revision")
        .map_err(store_error)?;
    let fields_present = scope.is_some()
        || release_digest.is_some()
        || payload_digest.is_some()
        || payload_kind.is_some()
        || payload_media_type.is_some()
        || admission_revision.is_some()
        || dependency_graph_revision.is_some()
        || dependency_graph_digest.is_some()
        || capability_grant_revision.is_some()
        || executor_abi.is_some()
        || policy_revision.is_some();
    if assignment.observation_revision == 0 {
        if !fields_present {
            return Ok(());
        }
    } else if scope.as_deref() == Some(assignment.installation_scope.as_str())
        && release_digest.as_deref() == Some(assignment.release_digest.as_str())
        && payload_digest.as_deref() == Some(assignment.payload_digest.as_str())
        && payload_kind.as_deref() == Some(assignment.payload_kind.as_str())
        && payload_media_type.as_deref() == Some(assignment.payload_media_type.as_str())
        && admission_revision == Some(assignment.admission_revision)
        && dependency_graph_revision == Some(assignment.dependency_graph_revision)
        && dependency_graph_digest.as_deref() == Some(assignment.dependency_graph_digest.as_str())
        && capability_grant_revision == Some(assignment.capability_grant_revision)
        && executor_abi.as_deref() == Some(assignment.executor_abi.as_str())
        && policy_revision.as_deref() == Some(assignment.policy_revision.as_str())
    {
        return Ok(());
    }
    Err(ModuleArtifactNodeReconciliationError::Store(
        "artifact node observed identity does not match its desired assignment".to_string(),
    ))
}

fn failure_from_row(
    row: &QueryResult,
    subject: &str,
) -> Result<Option<ModuleReconciliationFailure>, ModuleArtifactNodeReconciliationError> {
    let code: Option<String> = row.try_get("", "failure_code").map_err(store_error)?;
    let detail: Option<String> = row.try_get("", "failure_detail").map_err(store_error)?;
    match (code, detail) {
        (Some(code), Some(detail)) => Ok(Some(ModuleReconciliationFailure { code, detail })),
        (None, None) => Ok(None),
        _ => Err(ModuleArtifactNodeReconciliationError::Store(format!(
            "{subject} failure is incomplete"
        ))),
    }
}

fn parse_phase(
    value: &str,
) -> Result<ModuleReconciliationPhase, ModuleArtifactNodeReconciliationError> {
    ModuleReconciliationPhase::parse(value).ok_or_else(|| {
        ModuleArtifactNodeReconciliationError::Store(
            "artifact node assignment phase is invalid".to_string(),
        )
    })
}

fn parse_payload_kind(
    value: &str,
) -> Result<ArtifactPayloadKind, ModuleArtifactNodeReconciliationError> {
    match value {
        "rhai" => Ok(ArtifactPayloadKind::Rhai),
        "wasm_component" => Ok(ArtifactPayloadKind::WasmComponent),
        "static_promoted" => Ok(ArtifactPayloadKind::StaticPromoted),
        "sidecar" => Ok(ArtifactPayloadKind::Sidecar),
        _ => Err(ModuleArtifactNodeReconciliationError::Store(
            "artifact node assignment payload kind is invalid".to_string(),
        )),
    }
}

fn validate_report_identity(
    command: &ModuleArtifactNodeAssignmentReport,
    assignment: &ModuleArtifactNodeAssignment,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    if command.installation_scope != assignment.installation_scope
        || command.release_digest != assignment.release_digest
        || command.payload_digest != assignment.payload_digest
        || command.payload_kind != assignment.payload_kind
        || command.payload_media_type != assignment.payload_media_type
        || command.admission_revision != assignment.admission_revision
        || command.dependency_graph_revision != assignment.dependency_graph_revision
        || command.dependency_graph_digest != assignment.dependency_graph_digest
        || command.capability_grant_revision != assignment.capability_grant_revision
        || command.executor_abi != assignment.executor_abi
        || command.policy_revision != assignment.policy_revision
    {
        return Err(ModuleArtifactNodeReconciliationError::ObservationIdentityMismatch);
    }
    Ok(())
}

fn work_identity(
    reconciliation: &ModuleArtifactNodeReconciliation,
) -> ModuleArtifactNodeReconciliationWorkIdentity {
    ModuleArtifactNodeReconciliationWorkIdentity {
        reconciliation_id: reconciliation.reconciliation_id,
        reconciliation_revision: reconciliation.reconciliation_revision,
        topology_reference: reconciliation.topology_reference.clone(),
        topology_digest: reconciliation.topology_digest.clone(),
        policy_revision: reconciliation.policy_revision.clone(),
    }
}

async fn reserve_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    operation_kind: &str,
    request_digest: &str,
    principal_id: &str,
    context: Option<&ModuleCommandContext>,
) -> Result<Option<OperationRecord>, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let inserted = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_artifact_node_reconciliation_operations \
                 (idempotency_key, operation_kind, request_digest, principal_id, trace_id, correlation_id, created_at) \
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
    _context: Option<&ModuleCommandContext>,
) -> Result<Option<OperationRecord>, ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(connection.get_database_backend()).map_err(store_error)?;
    let Some(row) = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT operation_kind, request_digest, principal_id, reconciliation_id, \
                        reconciliation_revision, reconciliation_state_revision, reconciliation_status, \
                        node_id, installation_id, observation_revision, assignment_phase, \
                        (completed_at IS NOT NULL) AS completed \
                 FROM module_artifact_node_reconciliation_operations \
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
        reconciliation_id: optional_uuid_from_row(&row, "reconciliation_id", backend)?,
        reconciliation_revision: optional_revision_from_row(&row, "reconciliation_revision")?,
        reconciliation_state_revision: optional_revision_from_row(
            &row,
            "reconciliation_state_revision",
        )?,
        reconciliation_status: row
            .try_get::<Option<String>>("", "reconciliation_status")
            .map_err(store_error)?
            .as_deref()
            .map(ModuleArtifactNodeReconciliationStatus::parse)
            .transpose()?,
        node_id: optional_uuid_from_row(&row, "node_id", backend)?,
        installation_id: optional_uuid_from_row(&row, "installation_id", backend)?,
        observation_revision: optional_revision_from_row(&row, "observation_revision")?,
        assignment_phase: row
            .try_get::<Option<String>>("", "assignment_phase")
            .map_err(store_error)?
            .as_deref()
            .map(parse_phase)
            .transpose()?,
        completed: backend
            .bool_from_row(&row, "completed")
            .map_err(store_error)?,
    };
    if record.operation_kind != operation_kind
        || record.request_digest != request_digest
        || record.principal_id != principal_id
    {
        return Err(ModuleArtifactNodeReconciliationError::IdempotencyConflict);
    }
    Ok(Some(record))
}

async fn complete_request_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    receipt: &ModuleArtifactNodeReconciliationReceipt,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    complete_operation(
        transaction,
        idempotency_key,
        OperationCompletion {
            reconciliation_id: receipt.reconciliation_id,
            reconciliation_revision: receipt.reconciliation_revision,
            reconciliation_state_revision: receipt.reconciliation_state_revision,
            reconciliation_status: receipt.status,
            node_id: None,
            installation_id: None,
            observation_revision: None,
            assignment_phase: None,
        },
    )
    .await
}

async fn complete_report_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    receipt: &ModuleArtifactNodeAssignmentReportReceipt,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    complete_operation(
        transaction,
        idempotency_key,
        OperationCompletion {
            reconciliation_id: receipt.reconciliation_id,
            reconciliation_revision: receipt.reconciliation_revision,
            reconciliation_state_revision: receipt.reconciliation_state_revision,
            reconciliation_status: receipt.reconciliation_status,
            node_id: Some(receipt.node_id),
            installation_id: Some(receipt.installation_id),
            observation_revision: Some(receipt.observation_revision),
            assignment_phase: Some(receipt.phase),
        },
    )
    .await
}

async fn complete_operation(
    transaction: &DatabaseTransaction,
    idempotency_key: Uuid,
    completion: OperationCompletion,
) -> Result<(), ModuleArtifactNodeReconciliationError> {
    let backend = SupportedBackend::new(transaction.get_database_backend()).map_err(store_error)?;
    let updated = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "UPDATE module_artifact_node_reconciliation_operations \
                 SET reconciliation_id = {}, reconciliation_revision = {}, \
                     reconciliation_state_revision = {}, reconciliation_status = {}, \
                     node_id = {}, installation_id = {}, observation_revision = {}, \
                     assignment_phase = {}, completed_at = {} \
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
                backend.uuid_value(completion.reconciliation_id),
                revision_value(completion.reconciliation_revision)?,
                revision_value(completion.reconciliation_state_revision)?,
                completion.reconciliation_status.as_str().into(),
                backend.optional_uuid_value(completion.node_id),
                backend.optional_uuid_value(completion.installation_id),
                optional_revision_value(completion.observation_revision)?,
                completion
                    .assignment_phase
                    .map(|phase| phase.as_str().to_string())
                    .into(),
                backend.uuid_value(idempotency_key),
            ],
        ))
        .await
        .map_err(store_error)?;
    if updated.rows_affected() != 1 {
        return Err(ModuleArtifactNodeReconciliationError::IdempotencyConflict);
    }
    Ok(())
}

fn replay_request(
    operation: &OperationRecord,
) -> Result<ModuleArtifactNodeReconciliationReceipt, ModuleArtifactNodeReconciliationError> {
    if !operation.completed
        || operation.operation_kind != "request"
        || operation.node_id.is_some()
        || operation.installation_id.is_some()
        || operation.observation_revision.is_some()
        || operation.assignment_phase.is_some()
    {
        return Err(ModuleArtifactNodeReconciliationError::IdempotencyConflict);
    }
    Ok(ModuleArtifactNodeReconciliationReceipt {
        reconciliation_id: operation
            .reconciliation_id
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        reconciliation_revision: operation
            .reconciliation_revision
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        reconciliation_state_revision: operation
            .reconciliation_state_revision
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        status: operation
            .reconciliation_status
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        created: false,
    })
}

fn replay_report(
    operation: &OperationRecord,
) -> Result<ModuleArtifactNodeAssignmentReportReceipt, ModuleArtifactNodeReconciliationError> {
    if !operation.completed || operation.operation_kind != "report" {
        return Err(ModuleArtifactNodeReconciliationError::IdempotencyConflict);
    }
    Ok(ModuleArtifactNodeAssignmentReportReceipt {
        reconciliation_id: operation
            .reconciliation_id
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        reconciliation_revision: operation
            .reconciliation_revision
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        reconciliation_state_revision: operation
            .reconciliation_state_revision
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        reconciliation_status: operation
            .reconciliation_status
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        node_id: operation
            .node_id
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        installation_id: operation
            .installation_id
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        observation_revision: operation
            .observation_revision
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
        phase: operation
            .assignment_phase
            .ok_or(ModuleArtifactNodeReconciliationError::IdempotencyConflict)?,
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
) -> Result<Option<Uuid>, ModuleArtifactNodeReconciliationError> {
    backend
        .optional_uuid_from_row(row, column)
        .map_err(store_error)
}

fn revision_value(value: u64) -> Result<sea_orm::Value, ModuleArtifactNodeReconciliationError> {
    i64::try_from(value)
        .map(Into::into)
        .map_err(|_| ModuleArtifactNodeReconciliationError::RevisionOverflow)
}

fn optional_revision_value(
    value: Option<u64>,
) -> Result<sea_orm::Value, ModuleArtifactNodeReconciliationError> {
    match value {
        Some(value) => revision_value(value),
        None => Ok(sea_orm::Value::BigInt(None)),
    }
}

fn revision_from_row(
    row: &QueryResult,
    column: &str,
    allow_zero: bool,
) -> Result<u64, ModuleArtifactNodeReconciliationError> {
    let value: i64 = row.try_get("", column).map_err(store_error)?;
    if value < 0 || (!allow_zero && value == 0) {
        return Err(ModuleArtifactNodeReconciliationError::Store(format!(
            "artifact node reconciliation revision `{column}` is invalid"
        )));
    }
    u64::try_from(value).map_err(|_| ModuleArtifactNodeReconciliationError::RevisionOverflow)
}

fn optional_revision_from_row(
    row: &QueryResult,
    column: &str,
) -> Result<Option<u64>, ModuleArtifactNodeReconciliationError> {
    row.try_get::<Option<i64>>("", column)
        .map_err(store_error)?
        .map(|value| {
            if value <= 0 {
                Err(ModuleArtifactNodeReconciliationError::Store(format!(
                    "artifact node reconciliation revision `{column}` is invalid"
                )))
            } else {
                u64::try_from(value)
                    .map_err(|_| ModuleArtifactNodeReconciliationError::RevisionOverflow)
            }
        })
        .transpose()
}

fn digest_error(error: impl std::fmt::Display) -> ModuleArtifactNodeReconciliationError {
    ModuleArtifactNodeReconciliationError::Store(error.to_string())
}

fn store_error(error: impl std::fmt::Display) -> ModuleArtifactNodeReconciliationError {
    ModuleArtifactNodeReconciliationError::Store(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use rustok_events::{DomainEvent, EventEnvelope};
    use rustok_outbox::TransactionalEventWriter;
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};

    use super::*;

    #[test]
    fn closure_security_evidence_must_be_unique_clear_and_available() {
        use crate::{
            ModuleArtifactRegistryReleaseStatus as RegistryStatus,
            ModuleArtifactSecurityStatus as SecurityStatus, ModuleEffectivePolicyFact as Fact,
        };
        let clear = Fact::ArtifactSecurity {
            revision: 2,
            status: SecurityStatus::Clear,
            policy_revision: None,
            reason_code: None,
        };
        let registry = Fact::RegistryRelease {
            status: RegistryStatus::Unlisted,
        };
        assert_eq!(
            clear_security_evidence(&[clear.clone(), registry.clone()]).unwrap(),
            (2, RegistryStatus::Unlisted)
        );
        assert!(clear_security_evidence(std::slice::from_ref(&clear)).is_err());
        assert!(clear_security_evidence(std::slice::from_ref(&registry)).is_err());
        assert!(
            clear_security_evidence(&[clear.clone(), clear.clone(), registry.clone()]).is_err()
        );
        assert!(
            clear_security_evidence(&[clear.clone(), registry.clone(), registry.clone()]).is_err()
        );
        assert!(
            clear_security_evidence(&[
                clear,
                Fact::RegistryRelease {
                    status: RegistryStatus::Unavailable,
                }
            ])
            .is_err()
        );
        assert!(
            clear_security_evidence(&[
                Fact::ArtifactSecurity {
                    revision: 1,
                    status: SecurityStatus::Quarantined,
                    policy_revision: None,
                    reason_code: None,
                },
                registry
            ])
            .is_err()
        );
    }

    #[derive(Clone)]
    struct AllowAuthorizer;

    #[async_trait]
    impl ModuleArtifactNodeReconciliationAuthorizer for AllowAuthorizer {
        async fn authorize_request(
            &self,
            _transaction: &DatabaseTransaction,
            _command: &ModuleArtifactNodeReconciliationRequest,
        ) -> Result<(), ModuleArtifactNodeReconciliationError> {
            Ok(())
        }

        async fn authorize_assignment_claim(
            &self,
            _transaction: &DatabaseTransaction,
            _command: &ModuleArtifactNodeAssignmentClaimCommand,
        ) -> Result<(), ModuleArtifactNodeReconciliationError> {
            Ok(())
        }

        async fn authorize_assignment_heartbeat(
            &self,
            _transaction: &DatabaseTransaction,
            _command: &ModuleArtifactNodeAssignmentHeartbeatCommand,
        ) -> Result<(), ModuleArtifactNodeReconciliationError> {
            Ok(())
        }

        async fn authorize_report(
            &self,
            _transaction: &DatabaseTransaction,
            _command: &ModuleArtifactNodeAssignmentReport,
        ) -> Result<(), ModuleArtifactNodeReconciliationError> {
            Ok(())
        }
    }

    #[derive(Clone)]
    struct GrantTableAuthorizer;

    impl GrantTableAuthorizer {
        async fn require(
            tx: &DatabaseTransaction,
        ) -> Result<(), ModuleArtifactNodeReconciliationError> {
            if tx
                .query_one_raw(Statement::from_string(
                    DbBackend::Sqlite,
                    "SELECT 1 FROM fixture_node_grants".to_string(),
                ))
                .await
                .map_err(store_error)?
                .is_some()
            {
                Ok(())
            } else {
                Err(ModuleArtifactNodeReconciliationError::AuthorizationDenied(
                    "fixture node grant revoked".into(),
                ))
            }
        }
    }
    #[async_trait]
    impl ModuleArtifactNodeReconciliationAuthorizer for GrantTableAuthorizer {
        async fn authorize_request(
            &self,
            tx: &DatabaseTransaction,
            _: &ModuleArtifactNodeReconciliationRequest,
        ) -> Result<(), ModuleArtifactNodeReconciliationError> {
            Self::require(tx).await
        }
        async fn authorize_assignment_claim(
            &self,
            tx: &DatabaseTransaction,
            _: &ModuleArtifactNodeAssignmentClaimCommand,
        ) -> Result<(), ModuleArtifactNodeReconciliationError> {
            Self::require(tx).await
        }
        async fn authorize_assignment_heartbeat(
            &self,
            tx: &DatabaseTransaction,
            _: &ModuleArtifactNodeAssignmentHeartbeatCommand,
        ) -> Result<(), ModuleArtifactNodeReconciliationError> {
            Self::require(tx).await
        }
        async fn authorize_report(
            &self,
            tx: &DatabaseTransaction,
            _: &ModuleArtifactNodeAssignmentReport,
        ) -> Result<(), ModuleArtifactNodeReconciliationError> {
            Self::require(tx).await
        }
    }

    #[derive(Clone)]
    struct FixedTopology(ModuleArtifactNodeTopologySnapshot);

    #[async_trait]
    impl ModuleArtifactNodeTopologyResolver for FixedTopology {
        async fn resolve(
            &self,
            _policy_revision: &str,
        ) -> Result<ModuleArtifactNodeTopologySnapshot, ModuleArtifactNodeTopologyResolveError>
        {
            Ok(self.0.clone())
        }
    }

    #[derive(Clone, Default)]
    struct CapturingEventWriter(Arc<Mutex<Vec<EventEnvelope>>>);

    #[async_trait]
    impl TransactionalEventWriter for CapturingEventWriter {
        async fn write_event(
            &self,
            _transaction: &DatabaseTransaction,
            envelope: EventEnvelope,
        ) -> rustok_core::Result<()> {
            self.0.lock().expect("event writer lock").push(envelope);
            Ok(())
        }
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_readiness_state_shared_fence_serializes_owner_head_writes() {
        use std::time::Duration;
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("readiness_fence_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = db.begin().await.unwrap();
        setup
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        setup.execute_unprepared("CREATE TABLE module_artifact_node_reconciliation_state (state_id TEXT PRIMARY KEY, revision BIGINT NOT NULL, desired_reconciliation_id UUID, observed_reconciliation_id UUID, updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP); INSERT INTO module_artifact_node_reconciliation_state (state_id, revision) VALUES ('current', 0)").await.unwrap();
        setup.commit().await.unwrap();

        let effect = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        effect
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        let original = load_state_with_lock(&effect, StateLock::Shared)
            .await
            .unwrap();
        let worker_db = db.clone();
        let worker_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut writer = tokio::spawn(async move {
            let tx = crate::backend::begin_fenced_transaction(&worker_db)
                .await
                .unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {worker_schema}"))
                .await
                .unwrap();
            ready_tx.send(()).unwrap();
            let state = load_state(&tx, true).await.unwrap();
            advance_state(&tx, state.revision, state.revision + 1, None, None)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut writer)
                .await
                .is_err()
        );
        effect.commit().await.unwrap();
        writer.await.unwrap();

        let writer = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        writer
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        let state = load_state(&writer, true).await.unwrap();
        advance_state(&writer, state.revision, state.revision + 1, None, None)
            .await
            .unwrap();
        let worker_db = db.clone();
        let worker_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut effect = tokio::spawn(async move {
            let tx = crate::backend::begin_fenced_transaction(&worker_db)
                .await
                .unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {worker_schema}"))
                .await
                .unwrap();
            ready_tx.send(()).unwrap();
            let state = load_state_with_lock(&tx, StateLock::Shared).await.unwrap();
            tx.rollback().await.unwrap();
            state
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut effect)
                .await
                .is_err()
        );
        writer.commit().await.unwrap();
        let current = effect.await.unwrap();
        assert_eq!(current.revision, original.revision + 2);
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_reconciliation_waits_for_slug_before_state_and_allows_fk_reads() {
        use std::time::Duration;
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("reconciliation_lock_order_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        setup
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        setup.execute_unprepared(
            "CREATE TABLE module_artifact_activation_locks (scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL, PRIMARY KEY (scope_kind, scope_tenant_key, slug));
             CREATE TABLE module_artifact_installations (installation_id UUID PRIMARY KEY, slug TEXT NOT NULL, scope_kind TEXT NOT NULL, manifest_digest TEXT NOT NULL, payload_digest TEXT NOT NULL, payload_kind TEXT NOT NULL, dependency_graph_revision BIGINT NOT NULL, dependency_graph_digest TEXT NOT NULL, capability_grant_revision BIGINT NOT NULL, runtime_abi TEXT NOT NULL);
             CREATE TABLE module_artifact_admissions (installation_id UUID PRIMARY KEY, status TEXT NOT NULL, revision BIGINT NOT NULL, media_type TEXT NOT NULL);
             CREATE TABLE module_artifact_uninstall_operations (installation_id UUID NOT NULL);
             CREATE TABLE module_artifact_node_reconciliation_state (state_id TEXT PRIMARY KEY, revision BIGINT NOT NULL, desired_reconciliation_id UUID, observed_reconciliation_id UUID);
             CREATE TABLE module_artifact_node_reconciliation_assignments (reconciliation_id UUID NOT NULL, installation_id UUID NOT NULL);
             CREATE TABLE child_effect (installation_id UUID NOT NULL REFERENCES module_artifact_installations(installation_id))",
        ).await.unwrap();
        let id = Uuid::new_v4();
        let desired = Uuid::new_v4();
        let replacement = Uuid::new_v4();
        setup.execute_unprepared(&format!(
            "INSERT INTO module_artifact_installations VALUES ('{id}', 'forum', 'platform', '{}', '{}', 'rhai', 1, '{}', 1, 'rustok:module/runtime@1');
             INSERT INTO module_artifact_admissions VALUES ('{id}', 'active', 1, 'application/vnd.rustok.rhai.source.v1');
             INSERT INTO module_artifact_installations VALUES ('{replacement}', 'z_new', 'platform', '{}', '{}', 'rhai', 1, '{}', 1, 'rustok:module/runtime@1');
             INSERT INTO module_artifact_admissions VALUES ('{replacement}', 'active', 1, 'application/vnd.rustok.rhai.source.v1');
             INSERT INTO module_artifact_node_reconciliation_state VALUES ('current', 1, '{desired}', NULL);
             INSERT INTO module_artifact_node_reconciliation_assignments VALUES ('{desired}', '{id}')",
            digest('1'), digest('2'), digest('3'), digest('1'), digest('2'), digest('3'),
        )).await.unwrap();
        setup.commit().await.unwrap();

        let effect = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        effect
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        lock_installation_slugs(&effect, [id]).await.unwrap();
        let worker_db = db.clone();
        let worker_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut worker = tokio::spawn(async move {
            let tx = crate::backend::begin_fenced_transaction(&worker_db)
                .await
                .unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {worker_schema}"))
                .await
                .unwrap();
            ready_tx.send(()).unwrap();
            let result = lock_desired_state_with_installations(&tx, [replacement]).await;
            tx.rollback().await.unwrap();
            result
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut worker)
                .await
                .is_err()
        );
        // If reconciliation owned the state first, this would form a cycle.
        tokio::time::timeout(
            Duration::from_secs(3),
            load_state_with_lock(&effect, StateLock::Shared),
        )
        .await
        .expect("slug waiter must not hold the state row")
        .unwrap();
        effect.commit().await.unwrap();
        worker.await.unwrap().unwrap();

        let new_slug_holder = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        new_slug_holder
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        lock_installation_slugs(&new_slug_holder, [replacement])
            .await
            .unwrap();
        let worker_db = db.clone();
        let worker_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut worker = tokio::spawn(async move {
            let tx = crate::backend::begin_fenced_transaction(&worker_db)
                .await
                .unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {worker_schema}"))
                .await
                .unwrap();
            ready_tx.send(()).unwrap();
            let result = lock_desired_state_with_installations(&tx, [replacement]).await;
            tx.rollback().await.unwrap();
            result
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut worker)
                .await
                .is_err()
        );
        tokio::time::timeout(
            Duration::from_secs(3),
            load_state_with_lock(&new_slug_holder, StateLock::Shared),
        )
        .await
        .expect("new slug waiter must not hold state")
        .unwrap();
        new_slug_holder.commit().await.unwrap();
        worker.await.unwrap().unwrap();

        let writer = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        writer
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        lock_desired_state_after_slugs(&writer).await.unwrap();
        load_current_installation_identity(&writer, id, true)
            .await
            .unwrap();
        let child = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        child
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        // FK KEY SHARE must remain compatible with read-only identity locks.
        tokio::time::timeout(
            Duration::from_secs(3),
            child.execute_unprepared(&format!("INSERT INTO child_effect VALUES ('{id}')")),
        )
        .await
        .expect("FK must not wait on read-only identity evidence")
        .unwrap();
        child.commit().await.unwrap();
        writer.commit().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL database and role/schema privileges"]
    async fn postgres_stale_replacement_refuses_rls_filtered_absence() {
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let schema = format!("reconciliation_visibility_{}", Uuid::new_v4().simple());
        let role = format!("reconciliation_reader_{}", Uuid::new_v4().simple());
        let setup = db.begin().await.unwrap();
        setup.execute_unprepared(&format!("CREATE SCHEMA {schema}; CREATE ROLE {role} NOLOGIN; SET LOCAL search_path TO {schema};
            CREATE TABLE module_artifact_installations (id UUID);
            CREATE TABLE module_artifact_admissions (id UUID);
            CREATE TABLE module_artifact_uninstall_operations (id UUID);
            ALTER TABLE module_artifact_admissions ENABLE ROW LEVEL SECURITY;
            CREATE POLICY hidden_admissions ON module_artifact_admissions USING (FALSE);
            GRANT USAGE ON SCHEMA {schema} TO {role};
            GRANT SELECT ON ALL TABLES IN SCHEMA {schema} TO {role};")).await.unwrap();
        setup.commit().await.unwrap();
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        ensure_missing_installation_visibility(&tx).await.unwrap();
        tx.execute_unprepared(&format!("SET LOCAL ROLE {role}"))
            .await
            .unwrap();
        assert!(matches!(ensure_missing_installation_visibility(&tx).await,
            Err(ModuleArtifactNodeReconciliationError::Store(message)) if message.contains("complete visibility")));
        tx.rollback().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE; DROP ROLE {role}"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn final_health_report_rejects_stale_other_installation() {
        let db = database().await;
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let node_a = Uuid::new_v4();
        let node_b = Uuid::new_v4();
        insert_installation(&db, first).await;
        insert_installation(&db, second).await;
        db.execute_unprepared(&format!("UPDATE module_artifact_installations SET slug = 'other_module' WHERE installation_id = '{second}'")).await.unwrap();
        let mut targets = vec![
            ModuleArtifactNodeAssignmentTarget {
                node_id: node_a,
                installation_id: first,
            },
            ModuleArtifactNodeAssignmentTarget {
                node_id: node_b,
                installation_id: second,
            },
        ];
        targets.sort_by_key(assignment_sort_key);
        let topology_digest =
            module_artifact_node_topology_digest("topology:two-nodes", &targets).unwrap();
        let service = SeaOrmModuleArtifactNodeReconciliationService::with_infrastructure(
            db.clone(),
            AllowAuthorizer,
            FixedTopology(ModuleArtifactNodeTopologySnapshot {
                topology_reference: "topology:two-nodes".into(),
                topology_digest: topology_digest.clone(),
                assignments: targets,
            }),
            ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(CapturingEventWriter::default())),
        );
        let created = service
            .request(ModuleArtifactNodeReconciliationRequest {
                expected_reconciliation_state_revision: 0,
                policy_revision: digest('a'),
                topology_digest,
                context: ModuleCommandContext {
                    actor_id: Uuid::new_v4(),
                    tenant_id: None,
                    trace_id: "test:stale-other-member".into(),
                    correlation_id: Uuid::new_v4(),
                    idempotency_key: Uuid::new_v4(),
                },
            })
            .await
            .unwrap();
        for node_id in [node_a, node_b] {
            let work = service
                .claim_assignment(ModuleArtifactNodeAssignmentClaimCommand {
                    node_id,
                    agent_id: "node-agent-a".into(),
                })
                .await
                .unwrap()
                .unwrap();
            service
                .report(report_from_work(
                    &work,
                    ModuleReconciliationPhase::Prepared,
                    None,
                    None,
                    Uuid::new_v4(),
                ))
                .await
                .unwrap();
        }
        let evidence = || {
            Some(ModuleReconciliationEvidence {
                reference: "evidence:node".into(),
                digest: digest('e'),
            })
        };
        let work_a = service
            .claim_assignment(ModuleArtifactNodeAssignmentClaimCommand {
                node_id: node_a,
                agent_id: "node-agent-a".into(),
            })
            .await
            .unwrap()
            .unwrap();
        service
            .report(report_from_work(
                &work_a,
                ModuleReconciliationPhase::Healthy,
                evidence(),
                None,
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        let refresh_a = service
            .claim_assignment(ModuleArtifactNodeAssignmentClaimCommand {
                node_id: node_a,
                agent_id: "node-agent-a".into(),
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            refresh_a.assignment.phase,
            ModuleReconciliationPhase::Healthy
        );
        let state_before = service.state().await.unwrap();
        let renewed = service
            .report(report_from_work(
                &refresh_a,
                ModuleReconciliationPhase::Healthy,
                evidence(),
                None,
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        assert_eq!(
            renewed.observation_revision,
            refresh_a.expected_observation_revision + 1
        );
        assert_eq!(service.state().await.unwrap(), state_before);
        let work_b = service
            .claim_assignment(ModuleArtifactNodeAssignmentClaimCommand {
                node_id: node_b,
                agent_id: "node-agent-a".into(),
            })
            .await
            .unwrap()
            .unwrap();
        db.execute_unprepared(&format!(
            "UPDATE module_artifact_admissions SET revision = 2 WHERE installation_id = '{first}'"
        ))
        .await
        .unwrap();
        assert!(matches!(
            service
                .report(report_from_work(
                    &work_b,
                    ModuleReconciliationPhase::Healthy,
                    evidence(),
                    None,
                    Uuid::new_v4()
                ))
                .await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        assert!(service.state().await.unwrap().converged_id().is_none());
        let current = service.get(created.reconciliation_id).await.unwrap();
        assert_eq!(
            current.status,
            ModuleArtifactNodeReconciliationStatus::Activating
        );
        assert_eq!(
            current
                .assignments
                .iter()
                .find(|a| a.node_id == node_b)
                .unwrap()
                .phase,
            ModuleReconciliationPhase::Prepared
        );
    }

    #[tokio::test]
    async fn stale_desired_replacement_preserves_observed_and_claim_history() {
        let db = database().await;
        let serving_installation = Uuid::new_v4();
        let stale_installation = Uuid::new_v4();
        let node = Uuid::new_v4();
        insert_installation(&db, serving_installation).await;
        insert_installation(&db, stale_installation).await;
        db.execute_unprepared(&format!("UPDATE module_artifact_installations SET slug = 'stale_module' WHERE installation_id = '{stale_installation}'")).await.unwrap();
        let events = CapturingEventWriter::default();
        let topology_service = |id, reference: &str| {
            let assignments = vec![ModuleArtifactNodeAssignmentTarget {
                node_id: node,
                installation_id: id,
            }];
            let digest = module_artifact_node_topology_digest(reference, &assignments).unwrap();
            let service = SeaOrmModuleArtifactNodeReconciliationService::with_infrastructure(
                db.clone(),
                AllowAuthorizer,
                FixedTopology(ModuleArtifactNodeTopologySnapshot {
                    topology_reference: reference.into(),
                    topology_digest: digest.clone(),
                    assignments,
                }),
                ControlPlaneInfrastructure::default()
                    .with_transactional_event_writer(Arc::new(events.clone())),
            );
            (service, digest)
        };
        let (serving_owner, serving_digest) =
            topology_service(serving_installation, "topology:serving");
        let (stale_owner, stale_digest) = topology_service(stale_installation, "topology:stale");
        let actor = Uuid::new_v4();
        let request = |revision, topology_digest: &str| ModuleArtifactNodeReconciliationRequest {
            expected_reconciliation_state_revision: revision,
            policy_revision: digest('a'),
            topology_digest: topology_digest.into(),
            context: ModuleCommandContext {
                actor_id: actor,
                tenant_id: None,
                trace_id: "test:stale-desired".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        };
        let claim = ModuleArtifactNodeAssignmentClaimCommand {
            node_id: node,
            agent_id: "node-agent-a".into(),
        };
        let health = || {
            Some(ModuleReconciliationEvidence {
                reference: "evidence:serving".into(),
                digest: digest('e'),
            })
        };
        let initial = serving_owner
            .request(request(0, &serving_digest))
            .await
            .unwrap();
        let work = serving_owner
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        serving_owner
            .report(report_from_work(
                &work,
                ModuleReconciliationPhase::Prepared,
                None,
                None,
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        let work = serving_owner
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        serving_owner
            .report(report_from_work(
                &work,
                ModuleReconciliationPhase::Healthy,
                health(),
                None,
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        let serving_state = serving_owner.state().await.unwrap();
        let serving_row = serving_owner.get(initial.reconciliation_id).await.unwrap();
        assert_eq!(
            serving_state.converged_id(),
            Some(initial.reconciliation_id)
        );
        assert!(matches!(
            serving_owner
                .request(request(serving_state.revision, &serving_digest))
                .await,
            Err(ModuleArtifactNodeReconciliationError::NoReconciliationChange)
        ));

        let obsolete = stale_owner
            .request(request(serving_state.revision, &stale_digest))
            .await
            .unwrap();
        let work = stale_owner
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        stale_owner
            .report(report_from_work(
                &work,
                ModuleReconciliationPhase::Prepared,
                None,
                None,
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        let old_claim = stale_owner
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        let before = stale_owner.state().await.unwrap();
        let prior = stale_owner.get(obsolete.reconciliation_id).await.unwrap();
        assert_eq!(
            prior.status,
            ModuleArtifactNodeReconciliationStatus::Activating
        );
        assert_eq!(
            prior.assignments[0].active_claim_id,
            Some(old_claim.claim_id)
        );
        let retry = request(before.revision, &serving_digest);
        assert!(matches!(
            serving_owner.request(retry.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::ReconciliationInProgress)
        ));

        // A malformed visible owner identity is not evidence of staleness.
        db.execute_unprepared(&format!("UPDATE module_artifact_admissions SET media_type = ' ' WHERE installation_id = '{stale_installation}'")).await.unwrap();
        assert!(matches!(
            serving_owner.request(retry.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::Store(_))
        ));
        assert_eq!(
            stale_owner.get(obsolete.reconciliation_id).await.unwrap(),
            prior
        );
        db.execute_unprepared(&format!("UPDATE module_artifact_admissions SET media_type = 'application/vnd.rustok.rhai.source.v1', status = 'revoked' WHERE installation_id = '{stale_installation}'")).await.unwrap();
        // New desired must itself be admissible; do not fail the old set in isolation.
        assert!(matches!(
            stale_owner
                .request(request(before.revision, &stale_digest))
                .await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        assert_eq!(stale_owner.state().await.unwrap(), before);
        assert_eq!(
            stale_owner.get(obsolete.reconciliation_id).await.unwrap(),
            prior
        );

        db.execute_unprepared("CREATE TRIGGER fixture_rewrite_stale_failure AFTER UPDATE OF status ON module_artifact_node_reconciliations WHEN NEW.status = 'failed' BEGIN UPDATE module_artifact_node_reconciliations SET failure_detail = 'altered settlement' WHERE reconciliation_id = NEW.reconciliation_id; END").await.unwrap();
        assert!(matches!(
            serving_owner.request(retry.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        assert_eq!(stale_owner.state().await.unwrap(), before);
        assert_eq!(
            stale_owner.get(obsolete.reconciliation_id).await.unwrap(),
            prior
        );
        db.execute_unprepared("DROP TRIGGER fixture_rewrite_stale_failure")
            .await
            .unwrap();
        // The in-memory fixture writer records even rolled-back attempts.
        let event_count = events.0.lock().unwrap().len();
        let fresh = serving_owner.request(retry.clone()).await.unwrap();
        assert_eq!(fresh.reconciliation_state_revision, before.revision + 2);
        assert_eq!(
            fresh.reconciliation_revision,
            obsolete.reconciliation_revision + 1
        );
        let settled = serving_owner.get(obsolete.reconciliation_id).await.unwrap();
        assert_eq!(
            settled.status,
            ModuleArtifactNodeReconciliationStatus::Failed
        );
        assert_eq!(settled.failure.unwrap().code, "stale_installation_identity");
        assert_eq!(
            settled.assignments, prior.assignments,
            "DB terminal settlement is not physical claim drain"
        );
        assert_eq!(
            serving_owner.get(initial.reconciliation_id).await.unwrap(),
            serving_row
        );
        assert_eq!(
            serving_owner
                .get(fresh.reconciliation_id)
                .await
                .unwrap()
                .predecessor_reconciliation_id,
            Some(initial.reconciliation_id)
        );
        assert_eq!(
            serving_owner.state().await.unwrap().observed_id,
            Some(initial.reconciliation_id)
        );
        {
            let recorded = events.0.lock().unwrap();
            let new = &recorded[event_count..];
            assert_eq!(new.len(), 2);
            assert!(
                matches!(&new[0].event, DomainEvent::ModuleArtifactNodeReconciliationStatusChanged {
                reconciliation_id, reconciliation_state_revision, status, observed_reconciliation_id, failure_code, ..
            } if *reconciliation_id == obsolete.reconciliation_id && *reconciliation_state_revision == before.revision + 1
                && status == "failed" && *observed_reconciliation_id == Some(initial.reconciliation_id)
                && failure_code.as_deref() == Some("stale_installation_identity"))
            );
            assert!(
                matches!(&new[1].event, DomainEvent::ModuleArtifactNodeReconciliationRequested {
                reconciliation_id, reconciliation_state_revision, .. } if *reconciliation_id == fresh.reconciliation_id
                && *reconciliation_state_revision == fresh.reconciliation_state_revision)
            );
            assert_eq!(new[0].actor_id, Some(actor));
        }
        assert!(!serving_owner.request(retry).await.unwrap().created);
        assert_eq!(events.0.lock().unwrap().len(), event_count + 2);
        assert!(matches!(
            stale_owner
                .heartbeat_assignment(ModuleArtifactNodeAssignmentHeartbeatCommand {
                    claim_id: old_claim.claim_id,
                    agent_id: claim.agent_id.clone()
                })
                .await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        assert!(matches!(
            stale_owner
                .report(report_from_work(
                    &old_claim,
                    ModuleReconciliationPhase::Healthy,
                    health(),
                    None,
                    Uuid::new_v4()
                ))
                .await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        let work = serving_owner
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            work.reconciliation.reconciliation_id,
            fresh.reconciliation_id
        );
        assert_eq!(work.assignment.phase, ModuleReconciliationPhase::Pending);
        serving_owner
            .report(report_from_work(
                &work,
                ModuleReconciliationPhase::Prepared,
                None,
                None,
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        let work = serving_owner
            .claim_assignment(claim)
            .await
            .unwrap()
            .unwrap();
        serving_owner
            .report(report_from_work(
                &work,
                ModuleReconciliationPhase::Healthy,
                health(),
                None,
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        let final_state = serving_owner.state().await.unwrap();
        assert_eq!(final_state.converged_id(), Some(fresh.reconciliation_id));
        assert_eq!(
            serving_owner
                .get(initial.reconciliation_id)
                .await
                .unwrap()
                .status,
            ModuleArtifactNodeReconciliationStatus::Superseded
        );

        // Simulate owner head clearance without erasing history: sequence
        // must never restart from a nullable desired head.
        db.execute_unprepared("UPDATE module_artifact_node_reconciliation_state SET desired_reconciliation_id = NULL, observed_reconciliation_id = NULL WHERE state_id = 'current'").await.unwrap();
        let next = serving_owner
            .request(request(final_state.revision, &serving_digest))
            .await
            .unwrap();
        assert_eq!(
            next.reconciliation_revision,
            fresh.reconciliation_revision + 1
        );
    }

    #[tokio::test]
    async fn same_node_forward_work_and_transactional_authority_settlement_are_exact() {
        let db = database().await;
        db.execute_unprepared("CREATE TABLE fixture_node_grants (enabled INTEGER); INSERT INTO fixture_node_grants VALUES (1)").await.unwrap();
        let node = Uuid::new_v4();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        insert_installation(&db, first).await;
        insert_installation(&db, second).await;
        db.execute_unprepared(&format!("UPDATE module_artifact_installations SET slug = 'other_module' WHERE installation_id = '{second}'")).await.unwrap();
        let mut targets = vec![
            ModuleArtifactNodeAssignmentTarget {
                node_id: node,
                installation_id: first,
            },
            ModuleArtifactNodeAssignmentTarget {
                node_id: node,
                installation_id: second,
            },
        ];
        targets.sort_by_key(assignment_sort_key);
        let first = targets[0].installation_id;
        let second = targets[1].installation_id;
        let topology_digest =
            module_artifact_node_topology_digest("topology:two-installations", &targets).unwrap();
        let service = SeaOrmModuleArtifactNodeReconciliationService::with_infrastructure(
            db.clone(),
            GrantTableAuthorizer,
            FixedTopology(ModuleArtifactNodeTopologySnapshot {
                topology_reference: "topology:two-installations".into(),
                topology_digest: topology_digest.clone(),
                assignments: targets,
            }),
            ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(CapturingEventWriter::default())),
        );
        let request = ModuleArtifactNodeReconciliationRequest {
            expected_reconciliation_state_revision: 0,
            policy_revision: digest('a'),
            topology_digest,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "test:dual-installation".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        };
        db.execute_unprepared("CREATE TRIGGER fixture_revoke_node_request AFTER INSERT ON module_artifact_node_reconciliations BEGIN DELETE FROM fixture_node_grants; END").await.unwrap();
        assert!(matches!(
            service.request(request.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::AuthorizationDenied(
                _
            ))
        ));
        assert_eq!(service.state().await.unwrap().revision, 0);
        db.execute_unprepared("DROP TRIGGER fixture_revoke_node_request")
            .await
            .unwrap();
        let created = service.request(request).await.unwrap();
        let claim = ModuleArtifactNodeAssignmentClaimCommand {
            node_id: node,
            agent_id: "node-agent-a".into(),
        };
        // A successful claim UPDATE is not settlement if the DB rewrites
        // an otherwise-valid deadline or the payload binding.
        db.execute_unprepared("CREATE TRIGGER fixture_rewrite_claim AFTER UPDATE OF active_claim_id ON module_artifact_node_reconciliation_assignments WHEN NEW.active_claim_id IS NOT NULL BEGIN UPDATE module_artifact_node_reconciliation_assignments SET claim_expires_at = '2999-01-01T00:00:00.000+00:00' WHERE reconciliation_id = NEW.reconciliation_id AND installation_id = NEW.installation_id; END").await.unwrap();
        assert!(matches!(
            service.claim_assignment(claim.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        db.execute_unprepared("DROP TRIGGER fixture_rewrite_claim")
            .await
            .unwrap();
        db.execute_unprepared("CREATE TRIGGER fixture_revoke_node_claim AFTER UPDATE OF active_claim_id ON module_artifact_node_reconciliation_assignments WHEN NEW.active_claim_id IS NOT NULL BEGIN DELETE FROM fixture_node_grants; END").await.unwrap();
        assert!(matches!(
            service.claim_assignment(claim.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::AuthorizationDenied(
                _
            ))
        ));
        db.execute_unprepared("DROP TRIGGER fixture_revoke_node_claim")
            .await
            .unwrap();
        let work = service
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(work.assignment.installation_id, first);
        let heartbeat = ModuleArtifactNodeAssignmentHeartbeatCommand {
            claim_id: work.claim_id,
            agent_id: claim.agent_id.clone(),
        };
        db.execute_unprepared("CREATE TRIGGER fixture_rewrite_heartbeat AFTER UPDATE OF claim_expires_at ON module_artifact_node_reconciliation_assignments WHEN NEW.active_claim_id IS NOT NULL BEGIN UPDATE module_artifact_node_reconciliation_assignments SET claim_expires_at = '2999-01-01T00:00:00.000+00:00' WHERE reconciliation_id = NEW.reconciliation_id AND installation_id = NEW.installation_id; END").await.unwrap();
        assert!(matches!(
            service.heartbeat_assignment(heartbeat.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        db.execute_unprepared("DROP TRIGGER fixture_rewrite_heartbeat")
            .await
            .unwrap();
        let current = service
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert!(current.lease_issued_at >= work.lease_issued_at);
        assert!(current.remaining_window().unwrap() <= work.remaining_window().unwrap());
        assert_eq!(
            current,
            ModuleArtifactNodeAssignmentWorkItem {
                lease_issued_at: current.lease_issued_at,
                ..work.clone()
            },
            "failed heartbeat must not rewrite or consume the original lease"
        );
        service.heartbeat_assignment(heartbeat).await.unwrap();
        let prepared = report_from_work(
            &work,
            ModuleReconciliationPhase::Prepared,
            None,
            None,
            Uuid::new_v4(),
        );
        db.execute_unprepared(&format!("CREATE TRIGGER fixture_rewrite_report AFTER UPDATE OF observation_revision ON module_artifact_node_reconciliation_assignments BEGIN UPDATE module_artifact_node_reconciliation_assignments SET last_report_digest = '{}' WHERE reconciliation_id = NEW.reconciliation_id AND installation_id = NEW.installation_id; END", digest('f'))).await.unwrap();
        assert!(matches!(
            service.report(prepared.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        db.execute_unprepared("DROP TRIGGER fixture_rewrite_report")
            .await
            .unwrap();
        db.execute_unprepared("CREATE TRIGGER fixture_rewrite_report_receipt AFTER UPDATE OF completed_at ON module_artifact_node_reconciliation_operations WHEN NEW.operation_kind = 'report' BEGIN UPDATE module_artifact_node_reconciliation_operations SET observation_revision = NEW.observation_revision + 1 WHERE idempotency_key = NEW.idempotency_key; END").await.unwrap();
        assert!(matches!(
            service.report(prepared.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::IdempotencyConflict)
        ));
        db.execute_unprepared("DROP TRIGGER fixture_rewrite_report_receipt")
            .await
            .unwrap();
        db.execute_unprepared("CREATE TRIGGER fixture_revoke_node_report AFTER UPDATE OF observation_revision ON module_artifact_node_reconciliation_assignments BEGIN DELETE FROM fixture_node_grants; END").await.unwrap();
        assert!(matches!(
            service.report(prepared.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::AuthorizationDenied(
                _
            ))
        ));
        db.execute_unprepared("DROP TRIGGER fixture_revoke_node_report")
            .await
            .unwrap();
        service.report(prepared).await.unwrap();
        let healthy = service
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(healthy.assignment.installation_id, first);
        let evidence = || {
            Some(ModuleReconciliationEvidence {
                reference: "evidence:dual".into(),
                digest: digest('e'),
            })
        };
        service
            .report(report_from_work(
                &healthy,
                ModuleReconciliationPhase::Healthy,
                evidence(),
                None,
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        let other = service
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            other.assignment.installation_id, second,
            "healthy ordinal zero must not starve pending ordinal one"
        );
        service
            .report(report_from_work(
                &other,
                ModuleReconciliationPhase::Prepared,
                None,
                None,
                Uuid::new_v4(),
            ))
            .await
            .unwrap();
        let other = service
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(other.assignment.installation_id, second);
        let final_report = report_from_work(
            &other,
            ModuleReconciliationPhase::Healthy,
            evidence(),
            None,
            Uuid::new_v4(),
        );
        db.execute_unprepared("CREATE TRIGGER fixture_rewrite_activation AFTER UPDATE OF phase ON module_artifact_node_reconciliation_assignments WHEN NEW.phase = 'active' BEGIN UPDATE module_artifact_node_reconciliation_assignments SET phase = 'healthy' WHERE reconciliation_id = NEW.reconciliation_id AND installation_id = NEW.installation_id; END").await.unwrap();
        assert!(matches!(
            service.report(final_report.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        assert!(service.state().await.unwrap().converged_id().is_none());
        db.execute_unprepared("DROP TRIGGER fixture_rewrite_activation")
            .await
            .unwrap();
        assert_eq!(
            service
                .report(final_report)
                .await
                .unwrap()
                .reconciliation_status,
            ModuleArtifactNodeReconciliationStatus::Converged
        );
        assert_eq!(
            service.state().await.unwrap().converged_id(),
            Some(created.reconciliation_id)
        );
        assert!(
            service
                .get(created.reconciliation_id)
                .await
                .unwrap()
                .assignments
                .iter()
                .all(|row| row.phase == ModuleReconciliationPhase::Active)
        );
        // Monitoring prioritizes the oldest observation, with stable
        // revision/ordinal ties; a health receipt never grants Active.
        let active_state = service.state().await.unwrap();
        db.execute_unprepared("UPDATE module_artifact_node_reconciliation_assignments SET last_reported_at = '2000-01-01T00:00:00.000+00:00'").await.unwrap();
        let monitored_first = service
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(monitored_first.assignment.installation_id, first);
        assert_eq!(
            monitored_first.assignment.phase,
            ModuleReconciliationPhase::Active
        );
        let refresh = report_from_work(
            &monitored_first,
            ModuleReconciliationPhase::Healthy,
            evidence(),
            None,
            Uuid::new_v4(),
        );
        let receipt = service.report(refresh.clone()).await.unwrap();
        assert_eq!(receipt.phase, ModuleReconciliationPhase::Healthy);
        assert_eq!(
            receipt.observation_revision,
            monitored_first.expected_observation_revision + 1
        );
        assert_eq!(
            receipt.reconciliation_status,
            ModuleArtifactNodeReconciliationStatus::Converged
        );
        assert!(!service.report(refresh).await.unwrap().created);
        assert_eq!(service.state().await.unwrap(), active_state);
        assert!(
            service
                .get(created.reconciliation_id)
                .await
                .unwrap()
                .assignments
                .iter()
                .all(|row| row.phase == ModuleReconciliationPhase::Active)
        );
        let monitored_second = service
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(monitored_second.assignment.installation_id, second);
        let illegal = report_from_work(
            &monitored_second,
            ModuleReconciliationPhase::Active,
            evidence(),
            None,
            Uuid::new_v4(),
        );
        assert!(matches!(
            service.report(illegal).await,
            Err(ModuleArtifactNodeReconciliationError::InvalidCommand)
        ));
        let failure = report_from_work(
            &monitored_second,
            ModuleReconciliationPhase::Failed,
            None,
            Some(ModuleReconciliationFailure {
                code: "health_observation_unavailable".into(),
                detail: "current health could not be established".into(),
            }),
            Uuid::new_v4(),
        );
        assert_eq!(
            service.report(failure).await.unwrap().reconciliation_status,
            ModuleArtifactNodeReconciliationStatus::Degraded
        );
        assert!(service.state().await.unwrap().converged_id().is_none());
    }

    #[tokio::test]
    async fn owner_fences_topology_digest_converges_exact_identity_and_replays_reports() {
        let database = database().await;
        let installation_id = Uuid::new_v4();
        let node_id = Uuid::new_v4();
        insert_installation(&database, installation_id).await;
        let targets = vec![ModuleArtifactNodeAssignmentTarget {
            node_id,
            installation_id,
        }];
        let topology = ModuleArtifactNodeTopologySnapshot {
            topology_reference: "topology:node-a".to_string(),
            topology_digest: module_artifact_node_topology_digest("topology:node-a", &targets)
                .expect("topology digest"),
            assignments: targets,
        };
        let topology_digest = topology.topology_digest.clone();
        let events = CapturingEventWriter::default();
        let service = SeaOrmModuleArtifactNodeReconciliationService::with_infrastructure(
            database,
            AllowAuthorizer,
            FixedTopology(topology),
            ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(events.clone())),
        );
        let policy_revision = digest('a');
        let request = ModuleArtifactNodeReconciliationRequest {
            expected_reconciliation_state_revision: 0,
            policy_revision: policy_revision.clone(),
            topology_digest,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "test:artifact-node-reconciliation".to_string(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        };
        let mut mismatched_topology = request.clone();
        mismatched_topology.topology_digest = digest('f');
        mismatched_topology.context.idempotency_key = Uuid::new_v4();
        assert!(matches!(
            service.request(mismatched_topology).await,
            Err(ModuleArtifactNodeReconciliationError::TopologyDigestMismatch)
        ));
        let mut tenant_scoped = request.clone();
        tenant_scoped.context.tenant_id = Some(Uuid::new_v4());
        tenant_scoped.context.idempotency_key = Uuid::new_v4();
        assert!(matches!(
            service.request(tenant_scoped).await,
            Err(ModuleArtifactNodeReconciliationError::InvalidCommand)
        ));
        let created = service.request(request.clone()).await.expect("request");
        assert!(created.created);
        let operation = service
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT principal_id, trace_id, correlation_id
                 FROM module_artifact_node_reconciliation_operations
                 WHERE idempotency_key = ?1",
                vec![request.context.idempotency_key.to_string().into()],
            ))
            .await
            .expect("request operation query")
            .expect("request operation");
        let stored_actor: String = operation.try_get("", "principal_id").expect("stored actor");
        let stored_trace: Option<String> = operation.try_get("", "trace_id").expect("stored trace");
        let stored_correlation: Option<String> = operation
            .try_get("", "correlation_id")
            .expect("stored correlation");
        assert_eq!(stored_actor, request.context.actor_id.to_string());
        assert_eq!(
            stored_trace.as_deref(),
            Some(request.context.trace_id.as_str())
        );
        let expected_correlation = request.context.correlation_id.to_string();
        assert_eq!(
            stored_correlation.as_deref(),
            Some(expected_correlation.as_str())
        );
        let mut substituted_replay = request.clone();
        substituted_replay.topology_digest = digest('f');
        let mut tracing_replay = request.clone();
        tracing_replay.context.trace_id = "test:changed-trace".to_string();
        assert!(
            !service
                .request(request.clone())
                .await
                .expect("request replay")
                .created
        );
        assert!(matches!(
            service.request(substituted_replay).await,
            Err(ModuleArtifactNodeReconciliationError::IdempotencyConflict)
        ));
        assert!(
            !service
                .request(tracing_replay)
                .await
                .expect("changed observability context replays reconciliation request")
                .created
        );

        let claim = ModuleArtifactNodeAssignmentClaimCommand {
            node_id,
            agent_id: "node-agent-a".to_string(),
        };
        let physical_generation = Uuid::new_v4();
        service.db.execute_unprepared(&format!(
            "INSERT INTO module_artifact_blob_generations VALUES ('{physical_generation}', '{}', 'module-artifact/objects/platform/generations/{physical_generation}', 'published')", digest('2')
        )).await.unwrap();
        let initial = service
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(initial.payload_generation_id, Some(physical_generation));
        // Read the exact locator, even when the same digest exists at the
        // legacy path. This isolates the byte adapter from owner fixtures.
        {
            use crate::{ArtifactBlobStore, StorageArtifactBlobStore};
            use object_store::{ObjectStoreExt, path::Path};
            let storage = rustok_storage::StorageRuntime::in_memory();
            let blobs = StorageArtifactBlobStore::new(storage.clone());
            let payload = b"node generation locator fixture";
            let mut work = initial.clone();
            work.assignment.payload_digest = crate::installation::sha256_digest(payload);
            blobs
                .put_verified(&work.assignment.payload_digest, payload)
                .await
                .unwrap();
            assert!(matches!(
                blobs.get_assignment_verified(&work).await,
                Err(crate::ModuleInstallationError::BlobNotFound(_))
            ));
            let key = Path::from(format!(
                "module-artifact/objects/platform/generations/{physical_generation}"
            ));
            storage
                .objects
                .put(&key, payload.to_vec().into())
                .await
                .unwrap();
            assert_eq!(blobs.get_assignment_verified(&work).await.unwrap(), payload);
            work.payload_generation_id = Some(Uuid::new_v4());
            assert!(matches!(
                blobs.get_assignment_verified(&work).await,
                Err(crate::ModuleInstallationError::BlobNotFound(_))
            ));
            work.payload_generation_id = Some(physical_generation);
            storage
                .objects
                .put(&key, b"wrong bytes".to_vec().into())
                .await
                .unwrap();
            assert!(matches!(
                blobs.get_assignment_verified(&work).await,
                Err(crate::ModuleInstallationError::PayloadDigestMismatch { .. })
            ));
        }
        let mut wrong_generation = report_from_work(
            &initial,
            ModuleReconciliationPhase::Prepared,
            None,
            None,
            Uuid::new_v4(),
        );
        wrong_generation.payload_generation_id = Some(Uuid::new_v4());
        assert!(matches!(
            service.report(wrong_generation).await,
            Err(ModuleArtifactNodeReconciliationError::ObservationIdentityMismatch)
        ));
        assert!(initial.remaining_window().is_some());
        assert_eq!(initial.assignment.active_claim_id, Some(initial.claim_id));
        assert_eq!(
            initial.assignment.claim_expires_at,
            Some(initial.lease_expires_at)
        );
        let replay = service
            .claim_assignment(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(replay.claim_id, initial.claim_id);
        assert_eq!(replay.lease_expires_at, initial.lease_expires_at);
        assert!(replay.lease_issued_at >= initial.lease_issued_at);
        assert!(replay.remaining_window().unwrap() <= initial.remaining_window().unwrap());
        assert!(
            replayable_assignment_claim(
                &initial.assignment,
                "node-agent-a",
                initial.lease_expires_at
            )
            .is_none()
        );
        let heartbeat = ModuleArtifactNodeAssignmentHeartbeatCommand {
            claim_id: initial.claim_id,
            agent_id: "node-agent-a".into(),
        };
        let renewed = service
            .heartbeat_assignment(heartbeat.clone())
            .await
            .expect("live heartbeat");
        assert_eq!(renewed.claim_id, initial.claim_id);
        assert!(renewed.lease_issued_at >= replay.lease_issued_at);
        assert!(renewed.lease_issued_at < initial.lease_expires_at);
        assert!(renewed.lease_expires_at >= initial.lease_expires_at);
        assert!(renewed.remaining_window().is_some());
        assert!(
            service
                .claim_assignment(ModuleArtifactNodeAssignmentClaimCommand {
                    node_id,
                    agent_id: "different-agent".into(),
                })
                .await
                .unwrap()
                .is_none()
        );

        // Simulate the future generation collector replacing the active
        // physical identity. The minimal fixture deliberately has no CAS
        // transition triggers; the owner claim must still fail closed.
        let replacement_generation = Uuid::new_v4();
        service.db.execute_unprepared(&format!(
            "UPDATE module_artifact_blob_generations SET state='retired' WHERE generation_id='{physical_generation}';
             INSERT INTO module_artifact_blob_generations VALUES ('{replacement_generation}', '{}',
                 'module-artifact/objects/platform/generations/{replacement_generation}', 'published')",
            digest('2'),
        )).await.unwrap();
        assert!(matches!(
            service.claim_assignment(claim.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        assert!(matches!(
            service.heartbeat_assignment(heartbeat.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        assert!(matches!(
            service
                .report(report_from_work(
                    &initial,
                    ModuleReconciliationPhase::Prepared,
                    None,
                    None,
                    Uuid::new_v4()
                ))
                .await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        assert!(service.db.execute_unprepared(&format!(
            "UPDATE module_artifact_node_claim_payloads SET generation_id='{replacement_generation}' WHERE claim_id='{}'",
            initial.claim_id
        )).await.is_err(), "claim binding cannot be rewritten");
        assert!(
            service
                .db
                .execute_unprepared(&format!(
                    "DELETE FROM module_artifact_node_claim_payloads WHERE claim_id='{}'",
                    initial.claim_id
                ))
                .await
                .is_err(),
            "claim binding cannot be removed"
        );

        // A legacy SQLite timestamp cannot be safely compared lexically.
        service.db.execute_unprepared("UPDATE module_artifact_node_reconciliation_assignments SET claim_expires_at = '2999-01-01T00:00:00.123456+00:00'").await.unwrap();
        assert!(
            service
                .claim_assignment(claim.clone())
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            service.heartbeat_assignment(heartbeat.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        assert!(matches!(
            service
                .report(report_from_work(
                    &initial,
                    ModuleReconciliationPhase::Prepared,
                    None,
                    None,
                    Uuid::new_v4()
                ))
                .await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));

        service.db.execute_unprepared("UPDATE module_artifact_node_reconciliation_assignments SET claim_expires_at = '2000-01-01T00:00:00.000+00:00'").await.unwrap();
        assert!(matches!(
            service.heartbeat_assignment(heartbeat.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        assert!(matches!(
            service
                .report(report_from_work(
                    &initial,
                    ModuleReconciliationPhase::Prepared,
                    None,
                    None,
                    Uuid::new_v4()
                ))
                .await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        let prepared = service.claim_assignment(claim).await.unwrap().unwrap();
        assert_ne!(prepared.claim_id, initial.claim_id);
        assert_eq!(prepared.payload_generation_id, Some(replacement_generation));
        assert!(matches!(
            service.heartbeat_assignment(heartbeat.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        assert!(matches!(
            service
                .report(report_from_work(
                    &initial,
                    ModuleReconciliationPhase::Prepared,
                    None,
                    None,
                    Uuid::new_v4()
                ))
                .await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        let live_heartbeat = ModuleArtifactNodeAssignmentHeartbeatCommand {
            claim_id: prepared.claim_id,
            agent_id: "node-agent-a".into(),
        };

        service.db.execute_unprepared("UPDATE module_artifact_node_reconciliation_state SET desired_reconciliation_id = NULL").await.unwrap();
        assert!(matches!(
            service.heartbeat_assignment(live_heartbeat.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        assert!(matches!(
            service
                .report(report_from_work(
                    &prepared,
                    ModuleReconciliationPhase::Prepared,
                    None,
                    None,
                    Uuid::new_v4()
                ))
                .await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        service.db.execute_unprepared(&format!("UPDATE module_artifact_node_reconciliation_state SET desired_reconciliation_id = '{}'", created.reconciliation_id)).await.unwrap();
        service.db.execute_unprepared("UPDATE module_artifact_node_reconciliations SET status = 'failed', failed_at = CURRENT_TIMESTAMP, failure_code = 'test', failure_detail = 'test' ").await.unwrap();
        assert!(matches!(
            service.heartbeat_assignment(live_heartbeat.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        assert!(matches!(
            service
                .report(report_from_work(
                    &prepared,
                    ModuleReconciliationPhase::Prepared,
                    None,
                    None,
                    Uuid::new_v4()
                ))
                .await,
            Err(ModuleArtifactNodeReconciliationError::TerminalReconciliation)
        ));
        service.db.execute_unprepared("UPDATE module_artifact_node_reconciliations SET status = 'preparing', failed_at = NULL, failure_code = NULL, failure_detail = NULL").await.unwrap();
        service
            .db
            .execute_unprepared("UPDATE module_artifact_admissions SET revision = 2")
            .await
            .unwrap();
        assert!(matches!(
            service.heartbeat_assignment(live_heartbeat.clone()).await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        service
            .db
            .execute_unprepared("UPDATE module_artifact_admissions SET revision = 1")
            .await
            .unwrap();
        service
            .heartbeat_assignment(live_heartbeat)
            .await
            .expect("heartbeat after repair");

        let prepared_receipt = service
            .report(report_from_work(
                &prepared,
                ModuleReconciliationPhase::Prepared,
                None,
                None,
                Uuid::new_v4(),
            ))
            .await
            .expect("prepared report");
        assert_eq!(
            prepared_receipt.reconciliation_status,
            ModuleArtifactNodeReconciliationStatus::Activating
        );

        let healthy = service
            .claim_assignment(ModuleArtifactNodeAssignmentClaimCommand {
                node_id,
                agent_id: "node-agent-a".to_string(),
            })
            .await
            .expect("healthy claim")
            .expect("healthy work");
        let report = report_from_work(
            &healthy,
            ModuleReconciliationPhase::Healthy,
            Some(ModuleReconciliationEvidence {
                reference: "evidence:node-a".to_string(),
                digest: digest('e'),
            }),
            None,
            Uuid::new_v4(),
        );
        let converged = service
            .report(report.clone())
            .await
            .expect("healthy report");
        assert_eq!(
            converged.reconciliation_status,
            ModuleArtifactNodeReconciliationStatus::Converged
        );
        assert!(!service.report(report).await.expect("report replay").created);
        assert_eq!(
            service.state().await.expect("state").converged_id(),
            Some(created.reconciliation_id)
        );
        let reconciliation = service
            .get(created.reconciliation_id)
            .await
            .expect("reconciliation");
        assert_eq!(
            reconciliation.assignments[0].phase,
            ModuleReconciliationPhase::Active
        );
        let readiness =
            SeaOrmArtifactNodeReadiness::new(service.db.clone(), node_id).expect("node readiness");
        let deployment_revision =
            load_deployment_readiness_revision(&service.db, created.reconciliation_id)
                .await
                .expect("owner-issued deployment revision");
        assert_ne!(deployment_revision, policy_revision);
        assert_eq!(deployment_revision, reconciliation.policy_revision);
        // Neither legacy evidence nor a substituted deployment intent can
        // be reinterpreted as a valid deployment readiness revision.
        let reconciliation_id = created.reconciliation_id;
        service.db.execute_unprepared(&format!(
            "UPDATE module_artifact_node_reconciliations SET deployment_intent_revision = NULL WHERE reconciliation_id = '{reconciliation_id}'"
        )).await.unwrap();
        assert!(matches!(
            load_deployment_readiness_revision(&service.db, reconciliation_id).await,
            Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)
        ));
        service.db.execute_unprepared(&format!(
            "UPDATE module_artifact_node_reconciliations SET deployment_intent_revision = '{}' WHERE reconciliation_id = '{reconciliation_id}'", digest('e')
        )).await.unwrap();
        assert!(matches!(
            load_deployment_readiness_revision(&service.db, reconciliation_id).await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        service.db.execute_unprepared(&format!(
            "UPDATE module_artifact_node_reconciliations SET deployment_intent_revision = '{policy_revision}' WHERE reconciliation_id = '{reconciliation_id}'"
        )).await.unwrap();
        assert_eq!(
            load_deployment_readiness_revision(&service.db, reconciliation_id)
                .await
                .unwrap(),
            deployment_revision
        );
        let policy_revision = deployment_revision;
        let identity = InstallationIdentity {
            installation_scope: ModuleArtifactNodeInstallationScope::Platform,
            release_digest: digest('1'),
            payload_digest: digest('2'),
            payload_kind: ArtifactPayloadKind::Rhai,
            payload_media_type: "application/vnd.rustok.rhai.source.v1".to_string(),
            admission_revision: 1,
            dependency_graph_revision: 1,
            dependency_graph_digest: digest('3'),
            capability_grant_revision: 1,
            executor_abi: "rustok:module/runtime@1".to_string(),
        };
        readiness
            .require_active_identity(installation_id, &identity, &policy_revision)
            .await
            .expect("converged identity is executable");
        let tx = crate::backend::begin_snapshot_transaction(&service.db)
            .await
            .unwrap();
        let proof = ServingDeploymentReadiness::capture_on(
            &tx,
            node_id,
            &[(installation_id, identity.clone())],
        )
        .await
        .unwrap();
        assert!(
            ServingDeploymentReadiness::capture_on(
                &tx,
                Uuid::new_v4(),
                &[(installation_id, identity.clone())],
            )
            .await
            .is_err()
        );
        assert!(
            ServingDeploymentReadiness::capture_on(
                &tx,
                node_id,
                &[
                    (installation_id, identity.clone()),
                    (Uuid::new_v4(), identity.clone())
                ],
            )
            .await
            .is_err(),
            "a ready root cannot substitute for a missing dependency assignment"
        );
        tx.commit().await.unwrap();

        // SQLite already owns its write reservation at the serving fence.
        let tx = crate::backend::begin_fenced_transaction(&service.db)
            .await
            .unwrap();
        tx.execute_unprepared("UPDATE module_artifact_node_reconciliation_state SET revision = revision WHERE state_id = 'current'").await.unwrap();
        proof.require_current_on(&tx).await.unwrap();
        tx.rollback().await.unwrap();

        // Reject a changed observation even when its head/digest are intact.
        let tx = crate::backend::begin_fenced_transaction(&service.db)
            .await
            .unwrap();
        tx.execute_unprepared("UPDATE module_artifact_node_reconciliation_assignments SET observation_revision = observation_revision + 1").await.unwrap();
        assert!(proof.require_current_on(&tx).await.is_err());
        tx.rollback().await.unwrap();

        // Simulate head divergence and restoration while retaining the
        // original assignment digest. The old lease cannot be renewed.
        let tx = crate::backend::begin_fenced_transaction(&service.db)
            .await
            .unwrap();
        advance_state(
            &tx,
            proof.state.revision,
            proof.state.revision + 1,
            None,
            proof.state.observed_id,
        )
        .await
        .unwrap();
        assert!(proof.require_current_on(&tx).await.is_err());
        advance_state(
            &tx,
            proof.state.revision + 1,
            proof.state.revision + 2,
            proof.state.desired_id,
            proof.state.observed_id,
        )
        .await
        .unwrap();
        assert!(matches!(
            proof.require_current_on(&tx).await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        let renewed = ServingDeploymentReadiness::capture_on(
            &tx,
            node_id,
            &[(installation_id, identity.clone())],
        )
        .await
        .unwrap();
        renewed.require_current_on(&tx).await.unwrap();
        tx.rollback().await.unwrap();

        assert!(matches!(
            readiness
                .require_active_identity(installation_id, &identity, &digest('f'))
                .await,
            Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)
        ));
        service.db.execute_unprepared(
            "UPDATE module_artifact_node_reconciliation_state SET desired_reconciliation_id = NULL WHERE state_id = 'current'"
        ).await.unwrap();
        assert!(matches!(
            readiness
                .require_active_identity(installation_id, &identity, &policy_revision)
                .await,
            Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)
        ));
        service.db.execute_unprepared(&format!(
            "UPDATE module_artifact_node_reconciliation_state SET desired_reconciliation_id = '{reconciliation_id}' WHERE state_id = 'current'"
        )).await.unwrap();
        service
            .db
            .execute_unprepared(&format!(
                "UPDATE module_artifact_installations SET payload_digest = '{}' WHERE installation_id = '{installation_id}'",
                digest('9')
            ))
            .await
            .expect("mutate live identity");
        assert!(matches!(
            readiness
                .require_active_identity(installation_id, &identity, &policy_revision)
                .await,
            Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)
        ));
        service
            .db
            .execute_unprepared(&format!(
                "UPDATE module_artifact_installations SET payload_digest = '{}' WHERE installation_id = '{installation_id}'",
                digest('2')
            ))
            .await
            .expect("restore live identity");
        service
            .db
            .execute_unprepared(&format!(
                "UPDATE module_artifact_installations SET payload_kind = 'sidecar' WHERE installation_id = '{installation_id}'"
            ))
            .await
            .expect("mutate live payload kind");
        assert!(matches!(
            readiness
                .require_active_identity(installation_id, &identity, &policy_revision)
                .await,
            Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)
        ));
        service
            .db
            .execute_unprepared(&format!(
                "UPDATE module_artifact_installations SET payload_kind = 'rhai' WHERE installation_id = '{installation_id}'"
            ))
            .await
            .expect("restore live payload kind");
        service
            .db
            .execute_unprepared(&format!(
                "UPDATE module_artifact_admissions SET media_type = 'application/wasm' WHERE installation_id = '{installation_id}'"
            ))
            .await
            .expect("mutate live payload media type");
        assert!(matches!(
            readiness
                .require_active_identity(installation_id, &identity, &policy_revision)
                .await,
            Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)
        ));
        service
            .db
            .execute_unprepared(&format!(
                "UPDATE module_artifact_admissions SET media_type = 'application/vnd.rustok.rhai.source.v1' WHERE installation_id = '{installation_id}'"
            ))
            .await
            .expect("restore live payload media type");
        let active = service
            .claim_assignment(ModuleArtifactNodeAssignmentClaimCommand {
                node_id,
                agent_id: "node-agent-a".to_string(),
            })
            .await
            .expect("active claim")
            .expect("active work");
        let degraded = service
            .report(report_from_work(
                &active,
                ModuleReconciliationPhase::Failed,
                None,
                Some(ModuleReconciliationFailure {
                    code: "health_check_failed".to_string(),
                    detail: "the owner-issued health check failed".to_string(),
                }),
                Uuid::new_v4(),
            ))
            .await
            .expect("active failure report");
        assert_eq!(
            degraded.reconciliation_status,
            ModuleArtifactNodeReconciliationStatus::Degraded
        );
        assert_eq!(
            service.state().await.expect("degraded state").observed_id,
            None
        );
        assert!(matches!(
            readiness
                .require_active_identity(installation_id, &identity, &policy_revision)
                .await,
            Err(ModuleArtifactNodeReconciliationError::AssignmentUnavailable)
        ));
        service
            .db
            .execute_unprepared(&format!(
                "UPDATE module_artifact_admissions SET revision = 2 WHERE installation_id = '{installation_id}'"
            ))
            .await
            .expect("lifecycle revision update");
        assert!(matches!(
            service
                .claim_assignment(ModuleArtifactNodeAssignmentClaimCommand {
                    node_id,
                    agent_id: "node-agent-a".to_string(),
                })
                .await,
            Err(ModuleArtifactNodeReconciliationError::StaleReconciliation)
        ));
        let events = events.0.lock().expect("events lock");
        let request_event = events
            .iter()
            .find(|envelope| {
                matches!(
                    &envelope.event,
                    DomainEvent::ModuleArtifactNodeReconciliationRequested { .. }
                )
            })
            .expect("request event");
        assert_eq!(request_event.actor_id, Some(request.context.actor_id));
        assert_eq!(request_event.tenant_id, Uuid::nil());
        assert_eq!(
            request_event.trace_id.as_deref(),
            Some(request.context.trace_id.as_str())
        );
        assert_eq!(request_event.correlation_id, request.context.correlation_id);
        assert!(events.iter().any(|envelope| matches!(
            &envelope.event,
            DomainEvent::ModuleArtifactNodeReconciliationRequested { .. }
        )));
        assert!(events.iter().any(|envelope| matches!(
            &envelope.event,
            DomainEvent::ModuleArtifactNodeReconciliationStatusChanged { status, .. }
            if status == "converged"
        )));
        assert!(events.iter().any(|envelope| matches!(
            &envelope.event,
            DomainEvent::ModuleArtifactNodeReconciliationStatusChanged { status, .. }
            if status == "degraded"
        )));
    }

    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_artifact_heartbeat_rechecks_expiry_after_row_lock_wait() {
        async fn connection(url: &str) -> DatabaseConnection {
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
        let schema = format!("artifact_lease_test_{}", Uuid::new_v4().simple());
        locker.execute_unprepared(&format!("CREATE SCHEMA {schema}; SET search_path TO {schema}; \
            CREATE TABLE module_artifact_node_reconciliation_assignments (reconciliation_id UUID NOT NULL, \
            active_claim_id UUID NOT NULL, claimed_by_agent TEXT NOT NULL, claim_expires_at TIMESTAMPTZ NOT NULL)")).await.unwrap();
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
        let reconciliation = Uuid::new_v4();
        let claim = Uuid::new_v4();
        locker.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO module_artifact_node_reconciliation_assignments VALUES ($1,$2,'agent-a',clock_timestamp() + interval '2 seconds')",
            vec![reconciliation.into(), claim.into()])).await.unwrap();
        let tx = locker.begin().await.unwrap();
        tx.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT active_claim_id FROM module_artifact_node_reconciliation_assignments WHERE active_claim_id=$1 FOR UPDATE",
            vec![claim.into()])).await.unwrap();
        let task = tokio::spawn(async move {
            let worker_tx = worker.begin().await.unwrap();
            let result = heartbeat_assignment(
                &worker_tx,
                reconciliation,
                &ModuleArtifactNodeAssignmentHeartbeatCommand {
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
            Err(ModuleArtifactNodeReconciliationError::ClaimConflict)
        ));
        let row = locker.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT claim_expires_at <= clock_timestamp() AS expired FROM module_artifact_node_reconciliation_assignments WHERE active_claim_id=$1",
            vec![claim.into()])).await.unwrap().unwrap();
        assert!(row.try_get::<bool>("", "expired").unwrap());
        locker
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn narrow_agent_port_claims_without_topology_or_reconciliation_authoring_access() {
        let owner = crate::ModuleControlPlane::new(database().await).artifact_node_agent();

        assert!(
            owner
                .claim_assignment(ModuleArtifactNodeAssignmentClaimCommand {
                    node_id: Uuid::new_v4(),
                    agent_id: "node-agent-a".to_string(),
                })
                .await
                .expect("agent port claim")
                .is_none()
        );
    }

    #[test]
    fn rejects_agent_selected_activation_and_incomplete_identity() {
        let report = ModuleArtifactNodeAssignmentReport {
            claim_id: Uuid::new_v4(),
            reconciliation_id: Uuid::new_v4(),
            node_id: Uuid::new_v4(),
            installation_id: Uuid::new_v4(),
            expected_observation_revision: 0,
            phase: ModuleReconciliationPhase::Active,
            installation_scope: ModuleArtifactNodeInstallationScope::Platform,
            release_digest: digest('a'),
            payload_digest: digest('b'),
            payload_generation_id: None,
            payload_kind: ArtifactPayloadKind::Rhai,
            payload_media_type: "application/vnd.rustok.rhai.source.v1".to_string(),
            admission_revision: 1,
            dependency_graph_revision: 1,
            dependency_graph_digest: digest('c'),
            capability_grant_revision: 1,
            executor_abi: "rustok:module/runtime@1".to_string(),
            policy_revision: digest('d'),
            health_evidence: Some(ModuleReconciliationEvidence {
                reference: "evidence:node-a".to_string(),
                digest: digest('e'),
            }),
            failure: None,
            agent_id: "node-agent-a".to_string(),
            idempotency_key: Uuid::new_v4(),
        };
        assert!(matches!(
            validate_report(&report),
            Err(ModuleArtifactNodeReconciliationError::InvalidCommand)
        ));
        let mut incomplete_identity = report;
        incomplete_identity.phase = ModuleReconciliationPhase::Prepared;
        incomplete_identity.health_evidence = None;
        incomplete_identity.payload_media_type.clear();
        assert!(matches!(
            validate_report(&incomplete_identity),
            Err(ModuleArtifactNodeReconciliationError::InvalidCommand)
        ));
    }

    fn report_from_work(
        work: &ModuleArtifactNodeAssignmentWorkItem,
        phase: ModuleReconciliationPhase,
        health_evidence: Option<ModuleReconciliationEvidence>,
        failure: Option<ModuleReconciliationFailure>,
        idempotency_key: Uuid,
    ) -> ModuleArtifactNodeAssignmentReport {
        ModuleArtifactNodeAssignmentReport {
            claim_id: work.claim_id,
            reconciliation_id: work.reconciliation.reconciliation_id,
            node_id: work.assignment.node_id,
            installation_id: work.assignment.installation_id,
            expected_observation_revision: work.expected_observation_revision,
            phase,
            installation_scope: work.assignment.installation_scope,
            release_digest: work.assignment.release_digest.clone(),
            payload_digest: work.assignment.payload_digest.clone(),
            payload_generation_id: work.payload_generation_id,
            payload_kind: work.assignment.payload_kind,
            payload_media_type: work.assignment.payload_media_type.clone(),
            admission_revision: work.assignment.admission_revision,
            dependency_graph_revision: work.assignment.dependency_graph_revision,
            dependency_graph_digest: work.assignment.dependency_graph_digest.clone(),
            capability_grant_revision: work.assignment.capability_grant_revision,
            executor_abi: work.assignment.executor_abi.clone(),
            policy_revision: work.assignment.policy_revision.clone(),
            health_evidence,
            failure,
            agent_id: "node-agent-a".to_string(),
            idempotency_key,
        }
    }

    async fn database() -> DatabaseConnection {
        let database = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite database");
        database
            .execute_unprepared("PRAGMA foreign_keys = ON")
            .await
            .expect("foreign keys");
        database
            .execute_unprepared(
                "CREATE TABLE module_artifact_installations ( \
                 installation_id TEXT PRIMARY KEY, slug TEXT NOT NULL DEFAULT 'sample_module', scope_kind TEXT NOT NULL, manifest_digest TEXT NOT NULL, \
                 payload_digest TEXT NOT NULL, payload_kind TEXT NOT NULL, \
                 dependency_graph_revision INTEGER NOT NULL, \
                 dependency_graph_digest TEXT NOT NULL, capability_grant_revision INTEGER NOT NULL, \
                 runtime_abi TEXT NOT NULL)",
            )
            .await
            .expect("installations table");
        database
            .execute_unprepared(
                "CREATE TABLE module_artifact_admissions ( \
                 installation_id TEXT PRIMARY KEY, status TEXT NOT NULL, revision INTEGER NOT NULL, \
                 media_type TEXT NOT NULL)",
            )
            .await
            .expect("admissions table");
        database
            .execute_unprepared(
                "CREATE TABLE module_artifact_uninstall_operations (installation_id TEXT NOT NULL)",
            )
            .await
            .expect("uninstall operations table");
        database.execute_unprepared(
            "CREATE TABLE module_artifact_activation_locks (scope_kind TEXT NOT NULL, scope_tenant_key TEXT NOT NULL, slug TEXT NOT NULL, PRIMARY KEY (scope_kind, scope_tenant_key, slug))",
        ).await.expect("activation locks");
        crate::migrations::m20260814_000042_artifact_node_reconciliation::Migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("artifact node migration");
        crate::migrations::m20261127_000094_artifact_deployment_readiness::Migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("deployment readiness migration");
        database.execute_unprepared(
            "CREATE TABLE module_artifact_blob_generations (generation_id TEXT PRIMARY KEY, digest TEXT NOT NULL, storage_key TEXT NOT NULL, state TEXT NOT NULL)",
        ).await.expect("generation fixture");
        crate::migrations::m20261208_000234_bind_node_claim_payload_generation::Migration
            .up(&SchemaManager::new(&database))
            .await
            .expect("claim generation migration");
        database
    }

    async fn insert_installation(database: &DatabaseConnection, installation_id: Uuid) {
        database
            .execute_unprepared(&format!(
                "INSERT INTO module_artifact_installations ( \
                 installation_id, scope_kind, manifest_digest, payload_digest, payload_kind, \
                 dependency_graph_revision, dependency_graph_digest, capability_grant_revision, runtime_abi \
                 ) VALUES ('{installation_id}', 'platform', '{}', '{}', 'rhai', 1, '{}', 1, 'rustok:module/runtime@1')",
                digest('1'),
                digest('2'),
                digest('3'),
            ))
            .await
            .expect("installation");
        database
            .execute_unprepared(&format!(
                "INSERT INTO module_artifact_admissions (installation_id, status, revision, media_type) \
                 VALUES ('{installation_id}', 'active', 1, 'application/vnd.rustok.rhai.source.v1')"
            ))
            .await
            .expect("admission");
    }

    fn digest(character: char) -> String {
        format!("sha256:{}", character.to_string().repeat(64))
    }
}
