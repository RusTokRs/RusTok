//! Independently signed admission for preparing one replacement on an
//! installed monolith. This adapter never drains, migrates or starts a role.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use rustok_artifact_node_transport::GrpcInstallerController;
use rustok_installer::{InstallExecutionError, InstancePlacement};
use rustok_modules::{
    ModuleControlPlane, ModuleStaticDistributionAssignment,
    ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionInstallBinding, ModuleStaticDistributionRecoveryRequest,
    ModuleStaticDistributionRelease, ModuleStaticDistributionRole,
    ModuleStaticDistributionRolloutAuthorizer, ModuleStaticDistributionRolloutError,
    ModuleStaticDistributionRolloutReceipt, ModuleStaticDistributionRolloutRequest,
    ModuleStaticDistributionTopologyResolveError, ModuleStaticDistributionTopologyResolver,
    ModuleStaticDistributionTopologySnapshot, ModuleStaticNativeUpdateStage,
    module_static_distribution_topology_digest,
};
use sea_orm::{ConnectOptions, Database, DatabaseConnection};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use uuid::Uuid;

use crate::{
    CoreInstallTarget, InstallerOperationsTools,
    prepared_core::{TARGET_TIMEOUT, valid_digest, verify_core_supervisor_evidence},
};

pub const CORE_UPDATE_PREPARATION_CONTRACT: &str = "rustok.core_update_preparation";
const MAX_VALIDITY_SECONDS: i64 = 300;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdatePreparationPayload {
    pub contract: String,
    pub request: ModuleStaticDistributionRolloutRequest,
    pub binding: ModuleStaticDistributionInstallBinding,
    pub predecessor_rollout_id: Uuid,
    pub node_id: Uuid,
    pub placement: InstancePlacement,
    pub target: CoreInstallTarget,
    pub operations_release_id: Uuid,
    pub recovery_backup_digest: String,
    /// A verified recovery rehearsal is attested by the independent signer.
    pub recovery_evidence_digest: String,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdatePreparation {
    pub payload: CoreUpdatePreparationPayload,
    pub signature: String,
}

/// Credential-free owner projection for an independent maintenance signer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CoreUpdateDrainPlan {
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub node_id: Uuid,
    pub expected_plan_digest: String,
    pub candidate_artifact_digest: String,
    pub predecessor_artifact_digest: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub predecessor_pid: Option<u32>,
}

/// Environment-provisioned inputs, separate from the signed operator decision.
/// A candidate cannot choose the trust anchor, tools or controller endpoint.
pub struct CoreUpdateHost<'a> {
    pub supervisor_public_key: &'a str,
    pub instance_root: &'a Path,
    pub recovery_file: PathBuf,
    pub tools: InstallerOperationsTools,
    pub controller: GrpcInstallerController,
}

impl CoreUpdatePreparation {
    fn authority_at(
        &self,
        supervisor_public_key: &str,
        now: DateTime<Utc>,
    ) -> Result<UpdateStageAuthority, InstallExecutionError> {
        let payload = &self.payload;
        let (key_digest, document_digest) = verify_core_supervisor_evidence(
            payload,
            supervisor_public_key,
            &self.signature,
            "update preparation",
        )?;
        if payload.contract != CORE_UPDATE_PREPARATION_CONTRACT
            || payload.signer_key_digest != key_digest
            || payload.issued_at > now
            || payload.expires_at <= now
            || payload.expires_at - payload.issued_at
                > chrono::Duration::seconds(MAX_VALIDITY_SECONDS)
            || payload.predecessor_rollout_id.is_nil()
            || payload.node_id.is_nil()
            || payload.placement.instance_id.is_nil()
            || payload.operations_release_id.is_nil()
            || payload.binding.preparation_id.is_nil()
            || payload.request.distribution_release_id.is_nil()
            || payload.request.distribution_release_id != payload.binding.distribution_release_id
            || payload.request.expected_rollout_state_revision == 0
            || payload.request.expected_release_state_revision == 0
            || payload.request.expected_distribution_release_revision == 0
            || payload.request.installer_preparation_digest.is_some()
            || payload.request.context.tenant_id.is_some()
            || payload.request.context.validate().is_err()
            || !valid_digest(&payload.recovery_backup_digest)
            || !valid_digest(&payload.recovery_evidence_digest)
            || !valid_digest(&payload.binding.bundle_root_digest)
            || !valid_digest(&payload.binding.role_set_digest)
            || !matches!(&payload.binding.roles[..], [role]
                if role.role == ModuleStaticDistributionRole::Monolith
                    && valid_digest(&role.artifact_digest))
        {
            return Err(error("invalid or expired native update preparation"));
        }
        let mut command = payload.request.clone();
        command.installer_preparation_digest = Some(document_digest);
        let stage = ModuleStaticNativeUpdateStage {
            predecessor_rollout_id: payload.predecessor_rollout_id,
            node_id: payload.node_id.to_string(),
            expires_at: payload.expires_at,
        };
        Ok(UpdateStageAuthority {
            command,
            stage,
            issued_at: payload.issued_at,
        })
    }

    /// Read the current Prepared-to-Active plan without writing an approval.
    pub async fn inspect_drain_plan(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
        rollout_id: Uuid,
    ) -> Result<CoreUpdateDrainPlan, InstallExecutionError> {
        let p = &self.payload;
        let artifact = &p.binding.roles[0].artifact_digest;
        let (db, authority) = self.verify_inspection_host(host, database_url).await?;
        let node = p.node_id.to_string();
        let owner = ModuleControlPlane::new(db).static_distribution_rollout(authority, ());
        let plan = owner
            .inspect_native_drain_plan(rollout_id, &node)
            .await
            .map_err(|cause| error(format!("native drain plan unavailable: {cause}")))?;
        if plan.predecessor.rollout_id != p.predecessor_rollout_id
            || plan.candidate.distribution_release_id != p.binding.distribution_release_id
            || plan.candidate.bundle_root_digest != p.binding.bundle_root_digest
            || !matches!(
                (&plan.candidate.assignments[..], &plan.predecessor.assignments[..]),
                ([next], [old]) if next.node_id == node && old.node_id == node
                    && &next.candidate_artifact_digest == artifact
            )
        {
            return Err(error(
                "current native drain plan differs from signed update preparation",
            ));
        }
        Ok(CoreUpdateDrainPlan {
            rollout_id,
            predecessor_rollout_id: p.predecessor_rollout_id,
            node_id: p.node_id,
            expected_plan_digest: plan.plan_digest,
            candidate_artifact_digest: artifact.clone(),
            predecessor_pid: plan.predecessor_pid,
            predecessor_artifact_digest: plan.predecessor.assignments[0]
                .candidate_artifact_digest
                .clone(),
        })
    }

    /// Obtain the artifact and exact exit digests for the independent launch signer.
    pub async fn inspect_launch_plan(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
        rollout_id: Uuid,
    ) -> Result<crate::CoreUpdateLaunchPlanView, InstallExecutionError> {
        let p = &self.payload;
        let (db, authority) = self.verify_inspection_host(host, database_url).await?;
        let owner = ModuleControlPlane::new(db).static_distribution_rollout(authority, ());
        let plan = owner
            .inspect_native_launch_plan(rollout_id, &p.node_id.to_string())
            .await
            .map_err(|cause| error(format!("native launch plan unavailable: {cause}")))?;
        if plan.predecessor.rollout_id != p.predecessor_rollout_id
            || plan.candidate.distribution_release_id != p.binding.distribution_release_id
            || plan.candidate.bundle_root_digest != p.binding.bundle_root_digest
            || plan.candidate_artifact_digest != p.binding.roles[0].artifact_digest
        {
            return Err(error(
                "current native launch plan differs from signed update preparation",
            ));
        }
        Ok(crate::CoreUpdateLaunchPlanView::from_owner(plan, p.node_id))
    }

    /// Resolve the exact persisted boot from the owner for the worker signer.
    pub async fn inspect_worker_plan(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
        rollout_id: Uuid,
    ) -> Result<crate::CoreUpdateWorkerPlanView, InstallExecutionError> {
        let p = &self.payload;
        let (db, authority) = self.verify_inspection_host(host, database_url).await?;
        let owner = ModuleControlPlane::new(db).static_distribution_rollout(authority, ());
        let (plan, launch_expires_at) = owner
            .inspect_current_native_worker_plan(rollout_id, &p.node_id.to_string())
            .await
            .map_err(|cause| error(format!("native worker plan unavailable: {cause}")))?;
        if plan.launch.predecessor.rollout_id != p.predecessor_rollout_id
            || plan.launch.candidate.distribution_release_id != p.binding.distribution_release_id
            || plan.launch.candidate.bundle_root_digest != p.binding.bundle_root_digest
            || plan.boot.artifact_digest != p.binding.roles[0].artifact_digest
        {
            return Err(error(
                "current native worker plan differs from signed update preparation",
            ));
        }
        Ok(crate::CoreUpdateWorkerPlanView {
            boot: plan.boot,
            worker_plan_digest: plan.plan_digest,
            launch_expires_at,
        })
    }

    async fn verify_inspection_host(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
    ) -> Result<(DatabaseConnection, UpdateStageAuthority), InstallExecutionError> {
        let authority = self.authority_at(host.supervisor_public_key, Utc::now())?;
        let p = &self.payload;
        let artifact = &p.binding.roles[0].artifact_digest;
        let (db, tools_until) = verify_native_update_host(
            host,
            database_url,
            NativeUpdateHostEvidence {
                target: &p.target,
                placement: &p.placement,
                operations_release_id: p.operations_release_id,
                artifact_digest: artifact,
                recovery_backup_digest: &p.recovery_backup_digest,
            },
        )
        .await?;
        if Utc::now() >= authority.stage.expires_at.min(tools_until) {
            return Err(error(
                "native update preparation expired before plan inspection",
            ));
        }
        Ok((db, authority))
    }

    /// Submit only the preparation stage against the exact installed primary.
    /// The returned Modules receipt means Preparing, not installed or Active.
    pub async fn stage(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
    ) -> Result<ModuleStaticDistributionRolloutReceipt, InstallExecutionError> {
        let mut authority = self.authority_at(host.supervisor_public_key, Utc::now())?;
        let payload = &self.payload;
        let (db, tools_expires_at) = verify_native_update_host(
            host,
            database_url,
            NativeUpdateHostEvidence {
                target: &payload.target,
                placement: &payload.placement,
                operations_release_id: payload.operations_release_id,
                artifact_digest: &payload.binding.roles[0].artifact_digest,
                recovery_backup_digest: &payload.recovery_backup_digest,
            },
        )
        .await?;
        authority.stage.expires_at = authority.stage.expires_at.min(tools_expires_at);
        let command = authority.command.clone();
        let stage = authority.stage.clone();
        let owner = ModuleControlPlane::new(db).static_distribution_rollout(
            authority,
            SignedUpdateTopology {
                node: stage.node_id.clone(),
                binding: payload.binding.clone(),
            },
        );
        owner
            .request_native_update_stage(command, &payload.binding, &stage)
            .await
            .map_err(|cause| error(format!("native update preparation refused: {cause}")))
    }
}

pub(super) struct NativeUpdateHostEvidence<'a> {
    pub target: &'a CoreInstallTarget,
    pub placement: &'a InstancePlacement,
    pub operations_release_id: Uuid,
    pub artifact_digest: &'a str,
    pub recovery_backup_digest: &'a str,
}

pub(super) async fn verify_native_update_host(
    host: CoreUpdateHost<'_>,
    database_url: &str,
    evidence: NativeUpdateHostEvidence<'_>,
) -> Result<(DatabaseConnection, DateTime<Utc>), InstallExecutionError> {
    validate_update_endpoint(evidence.target, database_url)?;
    if !host.instance_root.is_absolute()
        || !host.recovery_file.is_absolute()
        || host.tools.release.payload.release_id != evidence.operations_release_id
    {
        return Err(error(
            "native update requires exact independently provisioned paths and tools",
        ));
    }
    let layout = verify_update_instance(host.instance_root, evidence.placement)?;
    let artifact = evidence.artifact_digest.to_owned();
    let staged = layout
        .deployment_cache_entry(&artifact)
        .map_err(|_| error("invalid native update artifact location"))?;
    let backup_digest = evidence.recovery_backup_digest.to_owned();
    let tools = tokio::task::spawn_blocking(move || {
        host.tools.verify(Utc::now())?;
        rustok_runtime::verify_native_artifact_digest(&staged, &artifact)
            .map_err(|_| error("staged native update image differs from the signed artifact"))?;
        rustok_runtime::verify_native_artifact_digest(&host.recovery_file, &backup_digest)
            .map_err(|_| error("native update backup differs from the signed recovery evidence"))?;
        Ok::<_, InstallExecutionError>(host.tools)
    })
    .await
    .map_err(|_| error("native update file verification did not complete"))??;
    let tools_expires_at = verify_update_controller(&host.controller, &tools).await?;
    let db = connect_update_target(database_url, evidence.target).await?;
    Ok((db, tools_expires_at))
}

pub(super) fn validate_update_endpoint(
    target: &CoreInstallTarget,
    database_url: &str,
) -> Result<(), InstallExecutionError> {
    target.require_endpoint(database_url)?;
    if url::Url::parse(database_url)
        .map_err(|_| error("invalid signed native update PostgreSQL endpoint"))?
        .query_pairs()
        .any(|(name, _)| name.eq_ignore_ascii_case("options"))
    {
        return Err(error(
            "native update does not accept PostgreSQL startup options",
        ));
    }
    Ok(())
}

pub(super) fn verify_update_instance(
    instance_root: &std::path::Path,
    placement: &InstancePlacement,
) -> Result<rustok_runtime::InstanceLayout, InstallExecutionError> {
    if !instance_root.is_absolute() {
        return Err(error(
            "native update instance needs its exact absolute path",
        ));
    }
    let invocation = std::env::current_dir()
        .map_err(|_| error("cannot resolve the update invocation directory"))?;
    let root = instance_root
        .to_str()
        .ok_or_else(|| error("native update instance root is not valid UTF-8"))?;
    let layout = rustok_runtime::inspect_instance_layout(root, invocation)
        .map_err(|_| error("cannot read the installed native instance marker"))?;
    if layout.placement() != placement
        || !std::fs::symlink_metadata(layout.marker()).is_ok_and(|entry| entry.is_file())
    {
        return Err(error(
            "native update instance differs from the signed placement",
        ));
    }
    Ok(layout)
}

pub(super) async fn verify_update_controller(
    controller: &rustok_artifact_node_transport::GrpcInstallerController,
    tools: &InstallerOperationsTools,
) -> Result<DateTime<Utc>, InstallExecutionError> {
    controller
        .verify_identity(&tools.release.payload)
        .await
        .map_err(error)?;
    let tools_expires_at = tools.release.payload.expires_at;
    if tools_expires_at <= Utc::now() {
        return Err(error("native update tools expired during verification"));
    }

    Ok(tools_expires_at)
}

pub(super) async fn connect_update_target(
    database_url: &str,
    target: &CoreInstallTarget,
) -> Result<DatabaseConnection, InstallExecutionError> {
    validate_update_endpoint(target, database_url)?;
    let mut options = ConnectOptions::new(database_url.to_owned());
    options
        .sqlx_logging(false)
        .set_schema_search_path("pg_catalog,public,pg_temp")
        .min_connections(1)
        .max_connections(2)
        .connect_timeout(TARGET_TIMEOUT)
        .acquire_timeout(TARGET_TIMEOUT);
    let db = timeout(TARGET_TIMEOUT, Database::connect(options))
        .await
        .map_err(|_| error("native update target verification connection timed out"))?
        .map_err(|_| error("cannot connect to the signed native update target"))?;
    if CoreInstallTarget::inspect(&db).await? != *target {
        return Err(error(
            "connected PostgreSQL primary differs from the signed native update target",
        ));
    }
    Ok(db)
}

struct SignedUpdateTopology {
    node: String,
    binding: ModuleStaticDistributionInstallBinding,
}

#[async_trait::async_trait]
impl ModuleStaticDistributionTopologyResolver for SignedUpdateTopology {
    async fn resolve(
        &self,
        release: &ModuleStaticDistributionRelease,
        policy_revision: &str,
    ) -> Result<
        ModuleStaticDistributionTopologySnapshot,
        ModuleStaticDistributionTopologyResolveError,
    > {
        let rejected = || {
            ModuleStaticDistributionTopologyResolveError::Store(
                "native release differs from signed update topology".into(),
            )
        };
        if release.distribution_release_id != self.binding.distribution_release_id
            || self.binding.roles != release.evidence.roles
        {
            return Err(rejected());
        }
        let topology_reference = format!("signed-native-update:{}", self.node);
        let assignments = vec![ModuleStaticDistributionAssignment {
            node_id: self.node.clone(),
            role: ModuleStaticDistributionRole::Monolith,
            candidate_artifact_digest: self.binding.roles[0].artifact_digest.clone(),
        }];
        let topology_digest =
            module_static_distribution_topology_digest(&topology_reference, &assignments)
                .map_err(|_| rejected())?;
        if policy_revision.is_empty() {
            return Err(rejected());
        }
        Ok(ModuleStaticDistributionTopologySnapshot {
            topology_reference,
            topology_digest,
            assignments,
        })
    }
}

struct UpdateStageAuthority {
    command: ModuleStaticDistributionRolloutRequest,
    stage: ModuleStaticNativeUpdateStage,
    issued_at: DateTime<Utc>,
}

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "native update approval permits only preparation of its exact successor".into(),
    )
}

#[async_trait::async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for UpdateStageAuthority {
    async fn authorize_native_update_stage(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        command: &ModuleStaticDistributionRolloutRequest,
        stage: &ModuleStaticNativeUpdateStage,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        let now = crate::prepared_core::rollout_authority_now(transaction).await?;
        if command == &self.command
            && stage == &self.stage
            && self.issued_at <= now
            && now < self.stage.expires_at
        {
            Ok(())
        } else {
            Err(denied())
        }
    }

    async fn authorize_request(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _: &ModuleStaticDistributionRolloutRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }
    async fn authorize_report(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _: &ModuleStaticDistributionAssignmentReport,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }
    async fn authorize_assignment_claim(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _: &ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }
    async fn authorize_assignment_heartbeat(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _: &ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }
    async fn authorize_recovery(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _: &ModuleStaticDistributionRecoveryRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }
}

fn error(message: impl Into<String>) -> InstallExecutionError {
    InstallExecutionError::new(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ed25519_dalek::{Signer, SigningKey};
    use rustok_modules::{ModuleCommandContext, ModuleStaticDistributionRoleArtifact};
    use sha2::{Digest, Sha256};

    fn fixture() -> (CoreUpdatePreparation, String, DateTime<Utc>) {
        let signing = SigningKey::from_bytes(&[64; 32]);
        let key = STANDARD.encode(signing.verifying_key().to_bytes());
        let digest = |value: char| format!("sha256:{}", value.to_string().repeat(64));
        let now = Utc::now();
        let release = Uuid::new_v4();
        let payload = CoreUpdatePreparationPayload {
            contract: CORE_UPDATE_PREPARATION_CONTRACT.into(),
            request: ModuleStaticDistributionRolloutRequest {
                distribution_release_id: release,
                expected_release_state_revision: 2,
                expected_distribution_release_revision: 2,
                expected_rollout_state_revision: 4,
                policy_revision: "fixture".into(),
                installer_preparation_digest: None,
                context: ModuleCommandContext {
                    actor_id: Uuid::new_v4(),
                    tenant_id: None,
                    trace_id: "stage:fixture".into(),
                    correlation_id: Uuid::new_v4(),
                    idempotency_key: Uuid::new_v4(),
                },
            },
            binding: ModuleStaticDistributionInstallBinding {
                preparation_id: Uuid::new_v4(),
                distribution_release_id: release,
                bundle_reference: format!("oci://test@{}", digest('b')),
                bundle_root_digest: digest('b'),
                role_set_digest: digest('c'),
                roles: vec![ModuleStaticDistributionRoleArtifact {
                    role: ModuleStaticDistributionRole::Monolith,
                    artifact_digest: digest('d'),
                }],
            },
            predecessor_rollout_id: Uuid::new_v4(),
            node_id: Uuid::new_v4(),
            placement: InstancePlacement::new("fixture"),
            target: CoreInstallTarget {
                system_identifier: "42".into(),
                database_oid: 123,
                database_name: "fixture".into(),
                server_address: "127.0.0.1".into(),
                server_port: 15432,
            },
            operations_release_id: Uuid::new_v4(),
            recovery_backup_digest: digest('e'),
            recovery_evidence_digest: digest('f'),
            signer_key_digest: format!(
                "sha256:{}",
                hex::encode(Sha256::digest(signing.verifying_key().to_bytes()))
            ),
            issued_at: now - chrono::Duration::seconds(1),
            expires_at: now + chrono::Duration::seconds(30),
        };
        let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
        let signature = STANDARD.encode(signing.sign(&bytes).to_bytes());
        (CoreUpdatePreparation { payload, signature }, key, now)
    }

    #[tokio::test]
    async fn signed_update_decision_can_only_stage_the_exact_candidate() {
        let (preparation, key, now) = fixture();
        let authority = preparation.authority_at(&key, now).unwrap();
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let tx = sea_orm::TransactionTrait::begin(&db).await.unwrap();
        authority
            .authorize_native_update_stage(&tx, &authority.command, &authority.stage)
            .await
            .unwrap();
        assert!(
            authority
                .authorize_request(&tx, &authority.command)
                .await
                .is_err()
        );
        let mut changed = authority.stage.clone();
        changed.predecessor_rollout_id = Uuid::new_v4();
        assert!(
            authority
                .authorize_native_update_stage(&tx, &authority.command, &changed)
                .await
                .is_err()
        );
        assert!(
            preparation
                .authority_at(&key, preparation.payload.expires_at)
                .is_err()
        );
        let mut changed = preparation.clone();
        changed.payload.binding.roles[0].artifact_digest = "f".repeat(64);
        assert!(changed.authority_at(&key, now).is_err());
        let mut changed = preparation;
        changed.payload.contract = crate::CORE_INSTALL_PREPARATION_CONTRACT.into();
        assert!(changed.authority_at(&key, now).is_err());
    }
}
