//! Operator authorization for worker start in one confirmed successor PID.
use chrono::{DateTime, Utc};
use rustok_installer::{InstallExecutionError, InstancePlacement};
use rustok_modules::{
    ModuleCommandContext, ModuleControlPlane, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutRequest,
    ModuleStaticNativeLaunchBootReceipt, ModuleStaticNativeWorkerAuthorizationCommand,
    ModuleStaticNativeWorkerPlan,
};
use rustok_runtime::{ManagedUpdateWorkerAdmission, NativeUpdateWorkerHandoff};
use sea_orm::DatabaseTransaction;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    CoreInstallTarget, CoreUpdateHost,
    prepared_core::{valid_digest, verify_core_supervisor_evidence},
    prepared_update::{NativeUpdateHostEvidence, verify_native_update_host},
};

pub const CORE_UPDATE_WORKERS_CONTRACT: &str = "rustok.core_update_workers";
pub const CORE_RECOVERY_WORKERS_CONTRACT: &str = "rustok.core_recovery_workers";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateWorkersPayload {
    pub contract: String,
    pub boot: ModuleStaticNativeLaunchBootReceipt,
    pub worker_plan_digest: String,
    pub actor_id: Uuid,
    pub placement: InstancePlacement,
    pub target: CoreInstallTarget,
    pub operations_release_id: Uuid,
    pub recovery_evidence_digest: String,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateWorkers {
    pub payload: CoreUpdateWorkersPayload,
    pub signature: String,
}

#[derive(Serialize)]
pub struct CoreUpdateWorkerPlanView {
    pub boot: ModuleStaticNativeLaunchBootReceipt,
    pub worker_plan_digest: String,
    pub launch_expires_at: DateTime<Utc>,
}

impl CoreUpdateWorkers {
    fn verified_digest(&self, key: &str, recovery: bool) -> Result<String, InstallExecutionError> {
        let p = &self.payload;
        let (contract, description) = if recovery {
            (CORE_RECOVERY_WORKERS_CONTRACT, "Recovery workers")
        } else {
            (CORE_UPDATE_WORKERS_CONTRACT, "update workers")
        };
        let (signer, evidence) =
            verify_core_supervisor_evidence(p, key, &self.signature, description)?;
        let now = Utc::now();
        if p.contract != contract
            || p.signer_key_digest != signer
            || p.issued_at > now
            || p.expires_at <= now
            || p.expires_at - p.issued_at
                > chrono::Duration::seconds(
                    ModuleStaticNativeWorkerAuthorizationCommand::MAX_LIFETIME_SECONDS,
                )
            || p.actor_id.is_nil()
            || p.operations_release_id.is_nil()
            || p.boot.rollout_id.is_nil()
            || p.boot.dispatch_key.is_nil()
            || p.boot.process_id == 0
            || Uuid::parse_str(&p.boot.node_id).is_err()
            || !valid_digest(&p.boot.artifact_digest)
            || !valid_digest(&p.boot.signed_evidence_digest)
            || !valid_digest(&p.worker_plan_digest)
            || !valid_digest(&p.recovery_evidence_digest)
        {
            return Err(error(
                "invalid signed worker identity, evidence or validity",
            ));
        }
        Ok(evidence)
    }

    fn command(
        &self,
        plan: &ModuleStaticNativeWorkerPlan,
        digest: String,
        tools_until: DateTime<Utc>,
        recovery: bool,
    ) -> Result<ModuleStaticNativeWorkerAuthorizationCommand, InstallExecutionError> {
        let p = &self.payload;
        if p.boot != plan.boot || p.worker_plan_digest != plan.plan_digest {
            return Err(error(
                "signed worker approval differs from the confirmed owner boot",
            ));
        }
        let purpose = if recovery { "recovery" } else { "update" };
        Ok(ModuleStaticNativeWorkerAuthorizationCommand {
            boot: p.boot.clone(),
            expected_plan_digest: p.worker_plan_digest.clone(),
            context: ModuleCommandContext {
                actor_id: p.actor_id,
                tenant_id: None,
                trace_id: format!("native-{purpose}-workers:{}", p.boot.rollout_id),
                correlation_id: p.boot.rollout_id,
                idempotency_key: Uuid::new_v5(
                    &Uuid::NAMESPACE_OID,
                    format!("rustok.native.{purpose}.workers:{digest}").as_bytes(),
                ),
            },
            worker_evidence_digest: digest,
            expires_at: p.expires_at.min(tools_until),
        })
    }

    pub async fn authorize(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
    ) -> Result<NativeUpdateWorkerHandoff, InstallExecutionError> {
        self.authorize_for(host, database_url, false).await
    }

    // The Modules owner opens and fences its own authorization transaction.
    pub async fn authorize_recovery(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
    ) -> Result<NativeUpdateWorkerHandoff, InstallExecutionError> {
        self.authorize_for(host, database_url, true).await
    }

    async fn authorize_for(
        &self,
        host: CoreUpdateHost<'_>,
        database_url: &str,
        recovery: bool,
    ) -> Result<NativeUpdateWorkerHandoff, InstallExecutionError> {
        let p = &self.payload;
        let digest = self.verified_digest(host.supervisor_public_key, recovery)?;
        let (db, tools_until) = verify_native_update_host(
            host,
            database_url,
            NativeUpdateHostEvidence {
                target: &p.target,
                placement: &p.placement,
                operations_release_id: p.operations_release_id,
                artifact_digest: &p.boot.artifact_digest,
                recovery_backup_digest: &p.recovery_evidence_digest,
            },
        )
        .await?;
        let read = ModuleControlPlane::new(db.clone())
            .static_distribution_rollout(WorkerAuthority::default(), ());
        let plan = if recovery {
            read.inspect_native_recovery_worker_plan(&p.boot).await
        } else {
            read.inspect_native_worker_plan(&p.boot).await
        }
        .map_err(|cause| error(format!("exact native worker plan unavailable: {cause}")))?;
        let command = self.command(&plan, digest, tools_until, recovery)?;
        let owner = ModuleControlPlane::new(db).static_distribution_rollout(
            WorkerAuthority {
                decision: Some(command.clone()),
                recovery,
            },
            (),
        );
        if recovery {
            owner
                .authorize_native_recovery_workers(command.clone())
                .await
        } else {
            owner.authorize_native_workers(command.clone()).await
        }
        .map_err(|cause| error(format!("native worker admission refused: {cause}")))?;
        Ok(NativeUpdateWorkerHandoff {
            rollout_id: p.boot.rollout_id,
            admission: ManagedUpdateWorkerAdmission {
                launch_dispatch: p.boot.dispatch_key,
                process_id: p.boot.process_id,
                admission_key: command.context.idempotency_key,
                worker_evidence_digest: command.worker_evidence_digest,
            },
            expires_unix_ms: command.expires_at.timestamp_millis(),
        })
    }
}

#[derive(Default)]
struct WorkerAuthority {
    decision: Option<ModuleStaticNativeWorkerAuthorizationCommand>,
    recovery: bool,
}

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "signed worker approval permits only its exact worker admission".into(),
    )
}

#[async_trait::async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for WorkerAuthority {
    async fn authorize_native_worker_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeWorkerAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if !self.recovery
            && self.decision.as_ref() == Some(command)
            && Utc::now() < command.expires_at
        {
            Ok(())
        } else {
            Err(denied())
        }
    }

    async fn authorize_native_recovery_worker_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeWorkerAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if self.recovery
            && self.decision.as_ref() == Some(command)
            && Utc::now() < command.expires_at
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
    use sha2::{Digest, Sha256};

    #[test]
    fn worker_signature_binds_pid_and_has_its_own_contract_and_window() {
        let key = SigningKey::from_bytes(&[8; 32]);
        let public = key.verifying_key().to_bytes();
        let now = Utc::now();
        let digest = |c: &str| format!("sha256:{}", c.repeat(64));
        let mut payload = CoreUpdateWorkersPayload {
            contract: CORE_UPDATE_WORKERS_CONTRACT.into(),
            boot: ModuleStaticNativeLaunchBootReceipt {
                rollout_id: Uuid::new_v4(),
                node_id: Uuid::new_v4().to_string(),
                dispatch_key: Uuid::new_v4(),
                signed_evidence_digest: digest("a"),
                artifact_digest: digest("b"),
                process_id: 61,
            },
            worker_plan_digest: digest("c"),
            actor_id: Uuid::new_v4(),
            placement: InstancePlacement::new("/test"),
            target: CoreInstallTarget {
                system_identifier: "1".into(),
                database_oid: 10,
                database_name: "test".into(),
                server_address: "127.0.0.1".into(),
                server_port: 5432,
            },
            operations_release_id: Uuid::new_v4(),
            recovery_evidence_digest: digest("d"),
            signer_key_digest: format!("sha256:{}", hex::encode(Sha256::digest(public))),
            issued_at: now - chrono::Duration::seconds(1),
            expires_at: now + chrono::Duration::seconds(15),
        };
        let sign = |payload: CoreUpdateWorkersPayload| {
            let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
            CoreUpdateWorkers {
                signature: STANDARD.encode(key.sign(&bytes).to_bytes()),
                payload,
            }
        };
        let trusted = STANDARD.encode(public);
        let mut signed = sign(payload.clone());
        assert_ne!(
            signed.verified_digest(&trusted, false).unwrap(),
            payload.boot.signed_evidence_digest
        );
        assert!(signed.verified_digest(&trusted, true).is_err());
        let mut recovery_payload = payload.clone();
        recovery_payload.contract = CORE_RECOVERY_WORKERS_CONTRACT.into();
        let recovery = sign(recovery_payload);
        assert!(recovery.verified_digest(&trusted, true).is_ok());
        assert!(recovery.verified_digest(&trusted, false).is_err());
        let wrong_key = SigningKey::from_bytes(&[9; 32]).verifying_key();
        assert!(
            signed
                .verified_digest(&STANDARD.encode(wrong_key.to_bytes()), false)
                .is_err()
        );
        signed.payload.boot.process_id += 1;
        assert!(signed.verified_digest(&trusted, false).is_err());
        payload.contract = crate::CORE_UPDATE_LAUNCH_CONTRACT.into();
        assert!(
            sign(payload.clone())
                .verified_digest(&trusted, false)
                .is_err()
        );
        payload.contract = CORE_UPDATE_WORKERS_CONTRACT.into();
        payload.expires_at = now + chrono::Duration::seconds(31);
        assert!(
            sign(payload.clone())
                .verified_digest(&trusted, false)
                .is_err()
        );
        payload.expires_at = now - chrono::Duration::seconds(1);
        assert!(sign(payload).verified_digest(&trusted, false).is_err());
    }
}
