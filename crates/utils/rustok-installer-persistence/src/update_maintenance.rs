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
use uuid::Uuid;

use crate::{
    CoreInstallTarget, CoreUpdateHost,
    prepared_core::{valid_digest, verify_core_supervisor_evidence},
    prepared_update::{NativeUpdateHostEvidence, verify_native_update_host},
};

pub const CORE_UPDATE_MAINTENANCE_CONTRACT: &str = "rustok.core_update_maintenance";
pub const CORE_UPDATE_ROLLBACK_REHEARSAL_CONTRACT: &str = "rustok.core_update_rollback_rehearsal";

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

impl CoreUpdateMaintenance {
    fn authority_at(
        &self,
        key: &str,
        now: DateTime<Utc>,
    ) -> Result<MaintenanceAuthority, InstallExecutionError> {
        let p = &self.payload;
        let (key_digest, evidence) =
            verify_core_supervisor_evidence(p, key, &self.signature, "maintenance approval")?;
        if p.contract != CORE_UPDATE_MAINTENANCE_CONTRACT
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
        Ok(MaintenanceAuthority {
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
    ) -> Result<(), InstallExecutionError> {
        let p = &self.payload;
        let r = &rehearsal.payload;
        let (signer, evidence) = verify_core_supervisor_evidence(
            r,
            trusted_key,
            &rehearsal.signature,
            "rollback rehearsal",
        )?;
        if r.contract != CORE_UPDATE_ROLLBACK_REHEARSAL_CONTRACT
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
                "rollback rehearsal rejected the predecessor on the expanded schema; no stop authorized",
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
        let now = Utc::now();
        let mut authority = self.authority_at(host.supervisor_public_key, now)?;
        self.verify_rollback_rehearsal(rehearsal, rehearsal_public_key, now)?;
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
        let owner = ModuleControlPlane::new(db).static_distribution_rollout(authority, ());
        let plan = owner
            .inspect_native_drain_plan(command.rollout_id, &command.node_id)
            .await
            .map_err(|cause| error(format!("native maintenance is not ready: {cause}")))?;
        self.verify_plan(&plan)?;
        // The owner rederives this same digest under its locks when it writes.
        // The read above grants nothing and need not be atomic with the write.
        owner
            .authorize_native_drain(command.clone())
            .await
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

struct MaintenanceAuthority {
    command: ModuleStaticNativeDrainAuthorizationCommand,
    issued_at: DateTime<Utc>,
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
        let now = Utc::now();
        if &self.command == command && self.issued_at <= now && now < self.command.expires_at {
            Ok(())
        } else {
            Err(denied())
        }
    }

    async fn authorize_request(
        &self,
        _: &ModuleStaticDistributionRolloutRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }
    async fn authorize_report(
        &self,
        _: &ModuleStaticDistributionAssignmentReport,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }
    async fn authorize_assignment_claim(
        &self,
        _: &ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }
    async fn authorize_assignment_heartbeat(
        &self,
        _: &ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        Err(denied())
    }
    async fn authorize_recovery(
        &self,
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
    use sha2::{Digest, Sha256};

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
        assert!(valid.authority_at(&maintenance_key, now).is_ok());
        assert!(
            valid
                .verify_rollback_rehearsal(&proof, &public, now)
                .is_ok()
        );
        assert!(
            valid
                .verify_rollback_rehearsal(&proof, &maintenance_key, now)
                .is_err()
        );
        let mut changed = proof.clone();
        changed.payload.expanded_journal_digest = format!("sha256:{}", "0".repeat(64));
        assert!(
            valid
                .verify_rollback_rehearsal(&changed, &public, now)
                .is_err()
        );

        let mut shared_key = payload.clone();
        shared_key.signer_key_digest = valid.payload.signer_key_digest.clone();
        let (decision, proof) = bind(shared_key, &maintenance_signer);
        assert!(
            decision
                .verify_rollback_rehearsal(&proof, &maintenance_key, now)
                .is_err()
        );
        let mut alias = payload.clone();
        alias.rehearsal_target.database_oid = alias.deployment_target.database_oid;
        let (decision, proof) = bind(alias, &signer);
        assert!(
            decision
                .verify_rollback_rehearsal(&proof, &public, now)
                .is_err()
        );
        let mut expiring = payload.clone();
        expiring.valid_until = now + chrono::Duration::seconds(10);
        let (decision, proof) = bind(expiring, &signer);
        assert!(
            decision
                .verify_rollback_rehearsal(&proof, &public, now)
                .is_err()
        );
        let mut wrong_artifact = payload.clone();
        wrong_artifact.predecessor_artifact_digest =
            wrong_artifact.candidate_artifact_digest.clone();
        let (decision, proof) = bind(wrong_artifact, &signer);
        assert!(
            decision
                .verify_rollback_rehearsal(&proof, &public, now)
                .is_err()
        );
        payload.outcome = CoreUpdateRollbackRehearsalOutcome::Incompatible;
        let (decision, proof) = bind(payload, &signer);
        assert!(
            decision
                .verify_rollback_rehearsal(&proof, &public, now)
                .unwrap_err()
                .to_string()
                .contains("no stop authorized")
        );
    }

    #[test]
    fn maintenance_requires_its_own_signature_and_exact_bounded_window() {
        let (signer, key, approval, now) = signed_fixture();
        let authority = approval.authority_at(&key, now).unwrap();
        assert_eq!(authority.command.expires_at, approval.payload.expires_at);
        assert_eq!(
            authority.command.expected_plan_digest,
            approval.payload.expected_plan_digest
        );
        assert!(
            approval
                .authority_at(&key, approval.payload.expires_at)
                .is_err()
        );

        let mut changed = approval.clone();
        changed.payload.predecessor_rollout_id = Uuid::new_v4();
        assert!(changed.authority_at(&key, now).is_err());

        let mut wrong_contract = approval.clone();
        wrong_contract.payload.contract = crate::CORE_UPDATE_PREPARATION_CONTRACT.into();
        wrong_contract.signature = sign(&signer, &wrong_contract.payload);
        assert!(wrong_contract.authority_at(&key, now).is_err());

        let mut too_long = approval;
        too_long.payload.expires_at = now + chrono::Duration::minutes(6);
        too_long.signature = sign(&signer, &too_long.payload);
        assert!(too_long.authority_at(&key, now).is_err());
    }
}
