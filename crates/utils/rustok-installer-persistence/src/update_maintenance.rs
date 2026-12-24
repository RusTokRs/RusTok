//! Operator-side adapter for one separately signed native maintenance window.
use chrono::{DateTime, Utc};
use rustok_installer::{InstallExecutionError, InstancePlacement};
use rustok_modules::{
    ModuleCommandContext, ModuleControlPlane, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutRequest,
    ModuleStaticNativeDrainAuthorizationCommand, ModuleStaticNativeDrainPlan,
};
use sea_orm::DatabaseTransaction;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    CoreInstallTarget, CoreUpdateDrainPlan, CoreUpdateHost,
    prepared_core::{valid_digest, verify_core_supervisor_evidence},
    prepared_update::{NativeUpdateHostEvidence, verify_native_update_host},
};

pub const CORE_UPDATE_MAINTENANCE_CONTRACT: &str = "rustok.core_update_maintenance";
pub const CORE_UPDATE_ROLLBACK_REHEARSAL_CONTRACT: &str = "rustok.core_update_rollback_rehearsal";
pub const CORE_RECOVERY_MAINTENANCE_CONTRACT: &str = "rustok.core_recovery_maintenance";
pub const CORE_RECOVERY_TARGET_REHEARSAL_CONTRACT: &str = "rustok.core_recovery_target_rehearsal";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MaintenancePurpose {
    Update,
    Recovery,
}

impl MaintenancePurpose {
    const fn approval_contract(self) -> &'static str {
        match self {
            Self::Update => CORE_UPDATE_MAINTENANCE_CONTRACT,
            Self::Recovery => CORE_RECOVERY_MAINTENANCE_CONTRACT,
        }
    }

    const fn rehearsal_contract(self) -> &'static str {
        match self {
            Self::Update => CORE_UPDATE_ROLLBACK_REHEARSAL_CONTRACT,
            Self::Recovery => CORE_RECOVERY_TARGET_REHEARSAL_CONTRACT,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreUpdateRollbackRehearsalOutcome {
    Compatible,
    Incompatible,
}

/// An independent verifier's attestation, not instructions to start or
/// restore a database. No test credentials are accepted by maintenance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateRollbackRehearsalPayload {
    pub contract: String,
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub expected_plan_digest: String,
    pub candidate_artifact_digest: String,
    pub predecessor_artifact_digest: String,
    /// Required for Recovery: the exact retained candidate exercised on the copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested_artifact_digest: Option<String>,
    pub deployment_target: CoreInstallTarget,
    pub rehearsal_target: CoreInstallTarget,
    pub source_backup_digest: String,
    pub expanded_journal_digest: String,
    pub read_write_evidence_digest: String,
    pub outcome: CoreUpdateRollbackRehearsalOutcome,
    pub checked_at: DateTime<Utc>,
    pub valid_until: DateTime<Utc>,
    pub signer_key_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateRollbackRehearsal {
    pub payload: CoreUpdateRollbackRehearsalPayload,
    pub signature: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateMaintenancePayload {
    pub contract: String,
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub node_id: Uuid,
    pub expected_plan_digest: String,
    pub candidate_artifact_digest: String,
    pub predecessor_artifact_digest: String,
    pub placement: InstancePlacement,
    pub target: CoreInstallTarget,
    pub operations_release_id: Uuid,
    pub recovery_backup_digest: String,
    pub recovery_evidence_digest: String,
    pub rollback_rehearsal_digest: String,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateMaintenance {
    pub payload: CoreUpdateMaintenancePayload,
    pub signature: String,
}

/// This receipt records the grant, not the process stop, a dispatch, or a
/// successor authorization. In particular it carries no agent claim IDs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CoreUpdateMaintenanceReceipt {
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub expected_plan_digest: String,
    pub maintenance_evidence_digest: String,
    pub expires_at: DateTime<Utc>,
}

/// Read-only operator-supplied coordinates. The plan still comes from Modules
/// and the same instance, controller, artifact and PostgreSQL checks apply.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreRecoveryDrainTarget {
    pub node_id: Uuid,
    pub placement: InstancePlacement,
    pub target: CoreInstallTarget,
    pub operations_release_id: Uuid,
    pub candidate_artifact_digest: String,
    pub recovery_backup_digest: String,
}

impl CoreRecoveryDrainTarget {
    pub async fn inspect_worker_plan(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
        rollout_id: Uuid,
    ) -> Result<crate::CoreUpdateWorkerPlanView, InstallExecutionError> {
        let (db, _) = verify_native_update_host(
            host,
            database_url,
            NativeUpdateHostEvidence {
                target: &self.target,
                placement: &self.placement,
                operations_release_id: self.operations_release_id,
                artifact_digest: &self.candidate_artifact_digest,
                recovery_backup_digest: &self.recovery_backup_digest,
            },
        )
        .await?;
        let (plan, launch_expires_at) = ModuleControlPlane::new(db)
            .static_distribution_rollout(MaintenanceAuthority(None), ())
            .inspect_current_native_recovery_worker_plan(rollout_id, &self.node_id.to_string())
            .await
            .map_err(|cause| error(format!("native Recovery worker plan unavailable: {cause}")))?;
        if plan.boot.artifact_digest != self.candidate_artifact_digest {
            return Err(error(
                "Recovery worker plan does not match the provisioned artifact",
            ));
        }
        Ok(crate::CoreUpdateWorkerPlanView {
            boot: plan.boot,
            worker_plan_digest: plan.plan_digest,
            launch_expires_at,
        })
    }

    pub async fn inspect_launch(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
        rollout_id: Uuid,
    ) -> Result<crate::CoreUpdateLaunchPlanView, InstallExecutionError> {
        let (db, _) = verify_native_update_host(
            host,
            database_url,
            NativeUpdateHostEvidence {
                target: &self.target,
                placement: &self.placement,
                operations_release_id: self.operations_release_id,
                artifact_digest: &self.candidate_artifact_digest,
                recovery_backup_digest: &self.recovery_backup_digest,
            },
        )
        .await?;
        let plan = ModuleControlPlane::new(db)
            .static_distribution_rollout(MaintenanceAuthority(None), ())
            .inspect_native_recovery_launch_plan(rollout_id, &self.node_id.to_string())
            .await
            .map_err(|cause| error(format!("native Recovery launch plan unavailable: {cause}")))?;
        if plan.candidate_artifact_digest != self.candidate_artifact_digest {
            return Err(error(
                "Recovery launch plan does not match the provisioned artifact",
            ));
        }
        Ok(crate::CoreUpdateLaunchPlanView::from_owner(
            plan,
            self.node_id,
        ))
    }

    pub async fn inspect(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
        rollout_id: Uuid,
    ) -> Result<CoreUpdateDrainPlan, InstallExecutionError> {
        let (db, _) = verify_native_update_host(
            host,
            database_url,
            NativeUpdateHostEvidence {
                target: &self.target,
                placement: &self.placement,
                operations_release_id: self.operations_release_id,
                artifact_digest: &self.candidate_artifact_digest,
                recovery_backup_digest: &self.recovery_backup_digest,
            },
        )
        .await?;
        let plan = ModuleControlPlane::new(db)
            .static_distribution_rollout(MaintenanceAuthority(None), ())
            .inspect_native_recovery_drain_plan(rollout_id, &self.node_id.to_string())
            .await
            .map_err(|cause| error(format!("native recovery plan unavailable: {cause}")))?;
        let ([next], [old]) = (
            &plan.candidate.assignments[..],
            &plan.predecessor.assignments[..],
        ) else {
            return Err(error("native recovery plan must contain one monolith"));
        };
        if next.candidate_artifact_digest != self.candidate_artifact_digest {
            return Err(error(
                "prepared recovery target differs from the provisioned artifact",
            ));
        }
        Ok(CoreUpdateDrainPlan {
            rollout_id,
            predecessor_rollout_id: plan.predecessor.rollout_id,
            node_id: self.node_id,
            expected_plan_digest: plan.plan_digest,
            candidate_artifact_digest: next.candidate_artifact_digest.clone(),
            predecessor_artifact_digest: old.candidate_artifact_digest.clone(),
            predecessor_pid: plan.predecessor_pid,
        })
    }
}

impl CoreUpdateMaintenance {
    fn authority_at(
        &self,
        key: &str,
        now: DateTime<Utc>,
        purpose: MaintenancePurpose,
    ) -> Result<VerifiedMaintenance, InstallExecutionError> {
        let p = &self.payload;
        let (key_digest, evidence) =
            verify_core_supervisor_evidence(p, key, &self.signature, "maintenance approval")?;
        if p.contract != purpose.approval_contract()
            || p.signer_key_digest != key_digest
            || p.rollout_id.is_nil()
            || p.predecessor_rollout_id.is_nil()
            || p.rollout_id == p.predecessor_rollout_id
            || p.node_id.is_nil()
            || p.placement.instance_id.is_nil()
            || p.operations_release_id.is_nil()
            || p.context.tenant_id.is_some()
            || p.context.validate().is_err()
            || p.issued_at > now
            || p.expires_at <= now
            || p.expires_at - p.issued_at
                > chrono::Duration::seconds(
                    ModuleStaticNativeDrainAuthorizationCommand::MAX_LIFETIME_SECONDS,
                )
            || !valid_digest(&p.expected_plan_digest)
            || !valid_digest(&p.candidate_artifact_digest)
            || !valid_digest(&p.predecessor_artifact_digest)
            || p.candidate_artifact_digest == p.predecessor_artifact_digest
            || !valid_digest(&p.recovery_backup_digest)
            || !valid_digest(&p.recovery_evidence_digest)
            || !valid_digest(&p.rollback_rehearsal_digest)
        {
            return Err(error("invalid or expired native maintenance approval"));
        }
        Ok(VerifiedMaintenance {
            purpose,
            recovery_journal_digest: None,
            issued_at: p.issued_at,
            command: ModuleStaticNativeDrainAuthorizationCommand {
                rollout_id: p.rollout_id,
                node_id: p.node_id.to_string(),
                expected_plan_digest: p.expected_plan_digest.clone(),
                maintenance_evidence_digest: evidence,
                expires_at: p.expires_at,
                context: p.context.clone(),
            },
        })
    }

    fn verify_plan(&self, plan: &ModuleStaticNativeDrainPlan) -> Result<(), InstallExecutionError> {
        let p = &self.payload;
        if plan.plan_digest != p.expected_plan_digest
            || plan.candidate.rollout_id != p.rollout_id
            || plan.predecessor.rollout_id != p.predecessor_rollout_id
            || !matches!(
                (&plan.candidate.assignments[..], &plan.predecessor.assignments[..]),
                ([next], [old]) if next.node_id == p.node_id.to_string() && old.node_id == next.node_id
                    && next.candidate_artifact_digest == p.candidate_artifact_digest
                    && old.candidate_artifact_digest == p.predecessor_artifact_digest
            )
        {
            return Err(error(
                "signed maintenance approval differs from the current native drain plan",
            ));
        }
        Ok(())
    }

    fn verify_rollback_rehearsal(
        &self,
        rehearsal: &CoreUpdateRollbackRehearsal,
        trusted_key: &str,
        now: DateTime<Utc>,
        purpose: MaintenancePurpose,
    ) -> Result<(), InstallExecutionError> {
        let p = &self.payload;
        let r = &rehearsal.payload;
        let correct_tested_artifact = match purpose {
            MaintenancePurpose::Update => r
                .tested_artifact_digest
                .as_ref()
                .is_none_or(|digest| digest == &p.predecessor_artifact_digest),
            MaintenancePurpose::Recovery => {
                r.tested_artifact_digest.as_ref() == Some(&p.candidate_artifact_digest)
            }
        };
        let (signer, evidence) = verify_core_supervisor_evidence(
            r,
            trusted_key,
            &rehearsal.signature,
            "rollback rehearsal",
        )?;
        if r.contract != purpose.rehearsal_contract()
            || !correct_tested_artifact
            || signer != r.signer_key_digest
            || signer == p.signer_key_digest
            || evidence != p.rollback_rehearsal_digest
            || r.rollout_id != p.rollout_id
            || r.predecessor_rollout_id != p.predecessor_rollout_id
            || r.expected_plan_digest != p.expected_plan_digest
            || r.candidate_artifact_digest != p.candidate_artifact_digest
            || r.predecessor_artifact_digest != p.predecessor_artifact_digest
            || r.deployment_target != p.target
            || r.source_backup_digest != p.recovery_backup_digest
            || r.rehearsal_target.system_identifier.trim().is_empty()
            || r.rehearsal_target.database_oid <= 0
            || r.rehearsal_target.database_name.trim().is_empty()
            || r.rehearsal_target.server_address.parse::<std::net::IpAddr>().is_err()
            || !(1..=65535).contains(&r.rehearsal_target.server_port)
            // Endpoint aliases or a different reported name are not proof
            // of a different database within the same PostgreSQL cluster.
            || (r.deployment_target.system_identifier == r.rehearsal_target.system_identifier
                && r.deployment_target.database_oid == r.rehearsal_target.database_oid)
            || !valid_digest(&r.expanded_journal_digest)
            || !valid_digest(&r.read_write_evidence_digest)
            || r.checked_at > p.issued_at
            || r.valid_until <= now
            || r.valid_until < p.expires_at
            || r.valid_until - r.checked_at > chrono::Duration::hours(1)
        {
            return Err(error(
                "rollback rehearsal is stale or does not bind the exact maintenance plan and isolated database",
            ));
        }
        if r.outcome != CoreUpdateRollbackRehearsalOutcome::Compatible {
            return Err(error(
                "maintenance rehearsal rejected the tested artifact on the copied schema; no stop authorized",
            ));
        }
        Ok(())
    }

    pub async fn authorize(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
        rehearsal: &CoreUpdateRollbackRehearsal,
        rehearsal_public_key: &str,
    ) -> Result<CoreUpdateMaintenanceReceipt, InstallExecutionError> {
        self.authorize_for(
            host,
            database_url,
            rehearsal,
            rehearsal_public_key,
            MaintenancePurpose::Update,
        )
        .await
    }

    // The Modules owner opens and fences its own authorization transaction.
    pub async fn authorize_recovery(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
        rehearsal: &CoreUpdateRollbackRehearsal,
        rehearsal_public_key: &str,
    ) -> Result<CoreUpdateMaintenanceReceipt, InstallExecutionError> {
        self.authorize_for(
            host,
            database_url,
            rehearsal,
            rehearsal_public_key,
            MaintenancePurpose::Recovery,
        )
        .await
    }

    async fn authorize_for(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
        rehearsal: &CoreUpdateRollbackRehearsal,
        rehearsal_public_key: &str,
        purpose: MaintenancePurpose,
    ) -> Result<CoreUpdateMaintenanceReceipt, InstallExecutionError> {
        let now = Utc::now();
        let mut authority = self.authority_at(host.supervisor_public_key, now, purpose)?;
        self.verify_rollback_rehearsal(rehearsal, rehearsal_public_key, now, purpose)?;
        if purpose == MaintenancePurpose::Recovery {
            authority.recovery_journal_digest =
                Some(rehearsal.payload.expanded_journal_digest.clone());
        }
        let p = &self.payload;
        let (db, tools_expires_at) = verify_native_update_host(
            host,
            database_url,
            NativeUpdateHostEvidence {
                target: &p.target,
                placement: &p.placement,
                operations_release_id: p.operations_release_id,
                artifact_digest: &p.candidate_artifact_digest,
                recovery_backup_digest: &p.recovery_backup_digest,
            },
        )
        .await?;
        authority.command.expires_at = authority.command.expires_at.min(tools_expires_at);
        let command = authority.command.clone();
        let owner = ModuleControlPlane::new(db)
            .static_distribution_rollout(MaintenanceAuthority(Some(authority)), ());
        let plan = match purpose {
            MaintenancePurpose::Update => {
                owner
                    .inspect_native_drain_plan(command.rollout_id, &command.node_id)
                    .await
            }
            MaintenancePurpose::Recovery => {
                owner
                    .inspect_native_recovery_drain_plan(command.rollout_id, &command.node_id)
                    .await
            }
        }
        .map_err(|cause| error(format!("native maintenance is not ready: {cause}")))?;
        self.verify_plan(&plan)?;
        // The owner rederives this same digest under its locks when it writes.
        match purpose {
            MaintenancePurpose::Update => owner.authorize_native_drain(command.clone()).await,
            MaintenancePurpose::Recovery => {
                owner.authorize_native_recovery_drain(command.clone()).await
            }
        }
        .map_err(|cause| error(format!("native maintenance refused: {cause}")))?;
        Ok(CoreUpdateMaintenanceReceipt {
            rollout_id: command.rollout_id,
            predecessor_rollout_id: p.predecessor_rollout_id,
            expected_plan_digest: command.expected_plan_digest,
            maintenance_evidence_digest: command.maintenance_evidence_digest,
            expires_at: command.expires_at,
        })
    }
}

struct MaintenanceAuthority(Option<VerifiedMaintenance>);

struct VerifiedMaintenance {
    purpose: MaintenancePurpose,
    recovery_journal_digest: Option<String>,
    command: ModuleStaticNativeDrainAuthorizationCommand,
    issued_at: DateTime<Utc>,
}

impl MaintenanceAuthority {
    fn authorize_exact(
        &self,
        command: &ModuleStaticNativeDrainAuthorizationCommand,
        purpose: MaintenancePurpose,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        let now = Utc::now();
        self.0
            .as_ref()
            .filter(|approval| {
                approval.purpose == purpose
                    && &approval.command == command
                    && approval.issued_at <= now
                    && now < approval.command.expires_at
            })
            .map(|_| ())
            .ok_or_else(denied)
    }
}

fn recovery_journal_digest(
    journal: &[(String, i64)],
) -> Result<String, ModuleStaticDistributionRolloutError> {
    let bytes = rustok_api::manifest_hash::canonical_json_bytes(&journal).map_err(|_| denied())?;
    Ok(format!("sha256:{}", hex::encode(Sha256::digest(bytes))))
}

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "native maintenance approval permits only its exact drain decision".into(),
    )
}

#[async_trait::async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for MaintenanceAuthority {
    async fn authorize_native_drain_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeDrainAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        self.authorize_exact(command, MaintenancePurpose::Update)
    }

    async fn authorize_native_recovery_drain_intent(
        &self,
        tx: &DatabaseTransaction,
        command: &ModuleStaticNativeDrainAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        self.authorize_exact(command, MaintenancePurpose::Recovery)?;
        let expected = self
            .0
            .as_ref()
            .and_then(|grant| grant.recovery_journal_digest.as_deref())
            .ok_or_else(denied)?;
        let mismatch = || {
            ModuleStaticDistributionRolloutError::AuthorizationDenied(
                "live migration journal does not match the retained artifact rehearsal".into(),
            )
        };
        let journal = rustok_migrations::verification::observe_postgres_migration_journal(tx)
            .await
            .map_err(|_| mismatch())?;
        if recovery_journal_digest(&journal)? != expected {
            return Err(mismatch());
        }
        Ok(())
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

    fn signed_fixture() -> (SigningKey, String, CoreUpdateMaintenance, DateTime<Utc>) {
        let signer = SigningKey::from_bytes(&[37; 32]);
        let key_bytes = signer.verifying_key().to_bytes();
        let key = STANDARD.encode(key_bytes);
        let digest = |byte: char| format!("sha256:{}", byte.to_string().repeat(64));
        let now = Utc::now();
        let payload = CoreUpdateMaintenancePayload {
            contract: CORE_UPDATE_MAINTENANCE_CONTRACT.into(),
            rollout_id: Uuid::new_v4(),
            predecessor_rollout_id: Uuid::new_v4(),
            node_id: Uuid::new_v4(),
            expected_plan_digest: digest('a'),
            candidate_artifact_digest: digest('b'),
            predecessor_artifact_digest: digest('c'),
            placement: InstancePlacement::new("maintenance-test"),
            target: CoreInstallTarget {
                system_identifier: "17".into(),
                database_oid: 42,
                database_name: "maintenance_test".into(),
                server_address: "127.0.0.1".into(),
                server_port: 5432,
            },
            operations_release_id: Uuid::new_v4(),
            recovery_backup_digest: digest('d'),
            recovery_evidence_digest: digest('e'),
            rollback_rehearsal_digest: digest('f'),
            signer_key_digest: format!("sha256:{}", hex::encode(Sha256::digest(key_bytes))),
            issued_at: now - chrono::Duration::seconds(1),
            expires_at: now + chrono::Duration::seconds(30),
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "maintenance-window".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        };
        let signature = sign(&signer, &payload);
        (
            signer,
            key,
            CoreUpdateMaintenance { payload, signature },
            now,
        )
    }

    fn sign(signer: &SigningKey, payload: &CoreUpdateMaintenancePayload) -> String {
        let bytes = rustok_api::manifest_hash::canonical_json_bytes(payload).unwrap();
        STANDARD.encode(signer.sign(&bytes).to_bytes())
    }

    #[test]
    fn maintenance_requires_an_independent_compatible_rehearsal_on_a_distinct_database() {
        let (maintenance_signer, maintenance_key, mut approval, now) = signed_fixture();
        let signer = SigningKey::from_bytes(&[39; 32]);
        let public = STANDARD.encode(signer.verifying_key().to_bytes());
        let fields = &approval.payload;
        let mut payload = CoreUpdateRollbackRehearsalPayload {
            contract: CORE_UPDATE_ROLLBACK_REHEARSAL_CONTRACT.into(),
            rollout_id: fields.rollout_id,
            predecessor_rollout_id: fields.predecessor_rollout_id,
            expected_plan_digest: fields.expected_plan_digest.clone(),
            candidate_artifact_digest: fields.candidate_artifact_digest.clone(),
            predecessor_artifact_digest: fields.predecessor_artifact_digest.clone(),
            tested_artifact_digest: None,
            deployment_target: fields.target.clone(),
            rehearsal_target: CoreInstallTarget {
                database_oid: 43,
                database_name: "rehearsal".into(),
                ..fields.target.clone()
            },
            source_backup_digest: fields.recovery_backup_digest.clone(),
            expanded_journal_digest: fields.recovery_backup_digest.clone(),
            read_write_evidence_digest: fields.recovery_evidence_digest.clone(),
            checked_at: now - chrono::Duration::seconds(5),
            valid_until: now + chrono::Duration::minutes(2),
            outcome: CoreUpdateRollbackRehearsalOutcome::Compatible,
            signer_key_digest: format!(
                "sha256:{}",
                hex::encode(Sha256::digest(signer.verifying_key().as_bytes()))
            ),
        };
        let mut bind = |payload: CoreUpdateRollbackRehearsalPayload, key: &SigningKey| {
            let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
            approval.payload.rollback_rehearsal_digest =
                format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
            approval.signature = sign(&maintenance_signer, &approval.payload);
            let signature = STANDARD.encode(key.sign(&bytes).to_bytes());
            (
                approval.clone(),
                CoreUpdateRollbackRehearsal { payload, signature },
            )
        };
        let (valid, proof) = bind(payload.clone(), &signer);
        assert!(
            valid
                .authority_at(&maintenance_key, now, MaintenancePurpose::Update)
                .is_ok()
        );
        assert!(
            valid
                .verify_rollback_rehearsal(&proof, &public, now, MaintenancePurpose::Update)
                .is_ok()
        );
        assert!(
            valid
                .verify_rollback_rehearsal(
                    &proof,
                    &maintenance_key,
                    now,
                    MaintenancePurpose::Update
                )
                .is_err()
        );
        let mut changed = proof.clone();
        changed.payload.expanded_journal_digest = format!("sha256:{}", "0".repeat(64));
        assert!(
            valid
                .verify_rollback_rehearsal(&changed, &public, now, MaintenancePurpose::Update)
                .is_err()
        );

        let mut shared_key = payload.clone();
        shared_key.signer_key_digest = valid.payload.signer_key_digest.clone();
        let (decision, proof) = bind(shared_key, &maintenance_signer);
        assert!(
            decision
                .verify_rollback_rehearsal(
                    &proof,
                    &maintenance_key,
                    now,
                    MaintenancePurpose::Update
                )
                .is_err()
        );
        let mut alias = payload.clone();
        alias.rehearsal_target.database_oid = alias.deployment_target.database_oid;
        let (decision, proof) = bind(alias, &signer);
        assert!(
            decision
                .verify_rollback_rehearsal(&proof, &public, now, MaintenancePurpose::Update)
                .is_err()
        );
        let mut expiring = payload.clone();
        expiring.valid_until = now + chrono::Duration::seconds(10);
        let (decision, proof) = bind(expiring, &signer);
        assert!(
            decision
                .verify_rollback_rehearsal(&proof, &public, now, MaintenancePurpose::Update)
                .is_err()
        );
        let mut wrong_artifact = payload.clone();
        wrong_artifact.predecessor_artifact_digest =
            wrong_artifact.candidate_artifact_digest.clone();
        let (decision, proof) = bind(wrong_artifact, &signer);
        assert!(
            decision
                .verify_rollback_rehearsal(&proof, &public, now, MaintenancePurpose::Update)
                .is_err()
        );
        let mut recovery_payload = payload.clone();
        recovery_payload.contract = CORE_RECOVERY_TARGET_REHEARSAL_CONTRACT.into();
        recovery_payload.tested_artifact_digest = Some(payload.candidate_artifact_digest.clone());
        let (mut recovery_decision, proof) = bind(recovery_payload.clone(), &signer);
        recovery_decision.payload.contract = CORE_RECOVERY_MAINTENANCE_CONTRACT.into();
        recovery_decision.signature = sign(&maintenance_signer, &recovery_decision.payload);
        let grant = recovery_decision
            .authority_at(&maintenance_key, now, MaintenancePurpose::Recovery)
            .unwrap();
        let command = grant.command.clone();
        let authority = MaintenanceAuthority(Some(grant));
        assert!(
            authority
                .authorize_exact(&command, MaintenancePurpose::Recovery)
                .is_ok()
        );
        assert!(
            authority
                .authorize_exact(&command, MaintenancePurpose::Update)
                .is_err()
        );
        assert!(
            MaintenanceAuthority(None)
                .authorize_exact(&command, MaintenancePurpose::Recovery)
                .is_err()
        );
        assert!(
            recovery_decision
                .authority_at(&maintenance_key, now, MaintenancePurpose::Update)
                .is_err()
        );
        assert!(
            valid
                .authority_at(&maintenance_key, now, MaintenancePurpose::Recovery)
                .is_err()
        );
        assert!(
            recovery_decision
                .verify_rollback_rehearsal(&proof, &public, now, MaintenancePurpose::Recovery)
                .is_ok()
        );
        assert!(
            recovery_decision
                .verify_rollback_rehearsal(&proof, &public, now, MaintenancePurpose::Update)
                .is_err()
        );
        let (update_decision, proof) = bind(payload.clone(), &signer);
        assert!(
            update_decision
                .verify_rollback_rehearsal(&proof, &public, now, MaintenancePurpose::Recovery)
                .is_err()
        );
        recovery_payload.tested_artifact_digest = Some(payload.predecessor_artifact_digest.clone());
        let (decision, proof) = bind(recovery_payload, &signer);
        assert!(
            decision
                .verify_rollback_rehearsal(&proof, &public, now, MaintenancePurpose::Recovery)
                .is_err()
        );

        payload.outcome = CoreUpdateRollbackRehearsalOutcome::Incompatible;
        let (decision, proof) = bind(payload, &signer);
        assert!(
            decision
                .verify_rollback_rehearsal(&proof, &public, now, MaintenancePurpose::Update)
                .unwrap_err()
                .to_string()
                .contains("no stop authorized")
        );
    }

    #[tokio::test]
    #[ignore = "requires a dedicated disposable RUSTOK_INSTALLER_RECOVERY_TEST_DATABASE_URL"]
    async fn recovery_stop_refuses_live_migration_journal_drift() {
        use sea_orm::{ConnectionTrait, Database, TransactionTrait};

        let url = std::env::var("RUSTOK_INSTALLER_RECOVERY_TEST_DATABASE_URL").unwrap();
        let endpoint = url::Url::parse(&url).unwrap();
        assert_eq!(endpoint.host_str(), Some("127.0.0.1"));
        assert!(endpoint.path().starts_with("/native_recovery_cli_test_"));
        let db = Database::connect(url.as_str()).await.unwrap();
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(
            "CREATE TABLE public.seaql_migrations (version varchar(255) PRIMARY KEY, applied_at bigint NOT NULL);
             INSERT INTO public.seaql_migrations VALUES ('b', 2), ('a', 1)",
        ).await.unwrap();
        let (signer, key, mut approval, now) = signed_fixture();
        approval.payload.contract = CORE_RECOVERY_MAINTENANCE_CONTRACT.into();
        approval.signature = sign(&signer, &approval.payload);
        let mut grant = approval
            .authority_at(&key, now, MaintenancePurpose::Recovery)
            .unwrap();
        grant.recovery_journal_digest =
            Some(recovery_journal_digest(&[("a".into(), 1), ("b".into(), 2)]).unwrap());
        let command = grant.command.clone();
        let authority = MaintenanceAuthority(Some(grant));
        assert!(
            authority
                .authorize_native_recovery_drain_intent(&tx, &command)
                .await
                .is_ok()
        );
        assert!(
            authority
                .authorize_native_drain_intent(&tx, &command)
                .await
                .is_err()
        );
        tx.execute_unprepared("INSERT INTO public.seaql_migrations VALUES ('newer', 3)")
            .await
            .unwrap();
        assert!(
            authority
                .authorize_native_recovery_drain_intent(&tx, &command)
                .await
                .unwrap_err()
                .to_string()
                .contains("migration journal")
        );
        tx.rollback().await.unwrap();
        db.close().await.unwrap();
    }

    #[test]
    fn maintenance_requires_its_own_signature_and_exact_bounded_window() {
        let (signer, key, approval, now) = signed_fixture();
        let authority = approval
            .authority_at(&key, now, MaintenancePurpose::Update)
            .unwrap();
        assert_eq!(authority.command.expires_at, approval.payload.expires_at);
        assert_eq!(
            authority.command.expected_plan_digest,
            approval.payload.expected_plan_digest
        );
        assert!(
            approval
                .authority_at(
                    &key,
                    approval.payload.expires_at,
                    MaintenancePurpose::Update
                )
                .is_err()
        );

        let mut changed = approval.clone();
        changed.payload.predecessor_rollout_id = Uuid::new_v4();
        assert!(
            changed
                .authority_at(&key, now, MaintenancePurpose::Update)
                .is_err()
        );

        let mut wrong_contract = approval.clone();
        wrong_contract.payload.contract = crate::CORE_UPDATE_PREPARATION_CONTRACT.into();
        wrong_contract.signature = sign(&signer, &wrong_contract.payload);
        assert!(
            wrong_contract
                .authority_at(&key, now, MaintenancePurpose::Update)
                .is_err()
        );

        let mut too_long = approval;
        too_long.payload.expires_at = now + chrono::Duration::minutes(6);
        too_long.signature = sign(&signer, &too_long.payload);
        assert!(
            too_long
                .authority_at(&key, now, MaintenancePurpose::Update)
                .is_err()
        );
    }
}
