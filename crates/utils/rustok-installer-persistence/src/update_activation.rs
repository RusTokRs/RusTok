//! Independent operator approval of a freshly renewed native successor.
use chrono::{DateTime, Utc};
use rustok_installer::{InstallExecutionError, InstancePlacement};
use rustok_modules::{
    ModuleCommandContext, ModuleControlPlane, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutRequest,
    ModuleStaticNativeActivationCommand, ModuleStaticNativeActivationPlan,
    ModuleStaticNativeActivationReceipt,
};
use sea_orm::DatabaseTransaction;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    CoreInstallTarget, CoreUpdateTrafficHost,
    prepared_core::{valid_digest, verify_core_supervisor_evidence},
};

pub const CORE_UPDATE_ACTIVATION_CONTRACT: &str = "rustok.core_update_activation";
pub const CORE_RECOVERY_ACTIVATION_CONTRACT: &str = "rustok.core_recovery_activation";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateActivationPayload {
    pub contract: String,
    pub rollout_id: Uuid,
    pub lease_key: Uuid,
    pub expected_generation: u64,
    pub observation_digest: String,
    pub artifact_digest: String,
    pub node_id: Uuid,
    pub actor_id: Uuid,
    pub placement: InstancePlacement,
    pub target: CoreInstallTarget,
    pub operations_release_id: Uuid,
    pub signer_key_digest: String,
    pub allow_degraded: bool,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateActivation {
    pub payload: CoreUpdateActivationPayload,
    pub signature: String,
}

pub async fn inspect_core_update_activation(
    host: CoreUpdateTrafficHost<'_>,
    url: &str,
    rollout_id: Uuid,
    lease_key: Uuid,
    node_id: Uuid,
) -> Result<ModuleStaticNativeActivationPlan, InstallExecutionError> {
    inspect_activation_for(host, url, rollout_id, lease_key, node_id, false).await
}

pub async fn inspect_core_recovery_activation(
    host: CoreUpdateTrafficHost<'_>,
    url: &str,
    rollout_id: Uuid,
    lease_key: Uuid,
    node_id: Uuid,
) -> Result<ModuleStaticNativeActivationPlan, InstallExecutionError> {
    inspect_activation_for(host, url, rollout_id, lease_key, node_id, true).await
}

async fn inspect_activation_for(
    host: CoreUpdateTrafficHost<'_>,
    url: &str,
    rollout_id: Uuid,
    lease_key: Uuid,
    node_id: Uuid,
    recovery: bool,
) -> Result<ModuleStaticNativeActivationPlan, InstallExecutionError> {
    let (db, _) = host.connect_live_update(url).await?;
    let owner =
        ModuleControlPlane::new(db).static_distribution_rollout(ActivationAuthority::ReadOnly, ());
    let plan = if recovery {
        owner
            .inspect_native_recovery_activation(rollout_id, lease_key)
            .await
    } else {
        owner.inspect_native_activation(rollout_id, lease_key).await
    }
    .map_err(|cause| error(format!("native activation plan unavailable: {cause}")))?;
    if plan.lease.bridge.boot.node_id != node_id.to_string() {
        return Err(error(
            "activation plan does not belong to the provisioned node",
        ));
    }
    Ok(plan)
}

impl CoreUpdateActivation {
    fn verified_digest(
        &self,
        key: &str,
        now: DateTime<Utc>,
    ) -> Result<String, InstallExecutionError> {
        self.verified_digest_for(key, now, false)
    }

    fn verified_digest_for(
        &self,
        key: &str,
        now: DateTime<Utc>,
        recovery: bool,
    ) -> Result<String, InstallExecutionError> {
        let p = &self.payload;
        let (signer, digest) = verify_core_supervisor_evidence(
            p,
            key,
            &self.signature,
            if recovery {
                "Recovery activation"
            } else {
                "update activation"
            },
        )?;
        if p.contract
            != if recovery {
                CORE_RECOVERY_ACTIVATION_CONTRACT
            } else {
                CORE_UPDATE_ACTIVATION_CONTRACT
            }
            || signer != p.signer_key_digest
            || (recovery && p.allow_degraded)
            || [
                p.rollout_id,
                p.lease_key,
                p.node_id,
                p.actor_id,
                p.operations_release_id,
            ]
            .iter()
            .any(Uuid::is_nil)
            || p.expected_generation < 2
            || !valid_digest(&p.observation_digest)
            || !valid_digest(&p.artifact_digest)
            || p.issued_at > now
            || p.expires_at <= now
            || p.expires_at - p.issued_at > chrono::Duration::seconds(5)
        {
            return Err(error(
                "invalid signed activation evidence, operator or validity",
            ));
        }
        Ok(digest)
    }

    pub async fn authorize(
        &self,
        host: CoreUpdateTrafficHost<'_>,
        url: &str,
        key: &str,
    ) -> Result<ModuleStaticNativeActivationReceipt, InstallExecutionError> {
        self.authorize_for(host, url, key, false).await
    }

    pub async fn authorize_recovery(
        &self,
        host: CoreUpdateTrafficHost<'_>,
        url: &str,
        key: &str,
    ) -> Result<ModuleStaticNativeActivationReceipt, InstallExecutionError> {
        self.authorize_for(host, url, key, true).await
    }

    async fn authorize_for(
        &self,
        host: CoreUpdateTrafficHost<'_>,
        url: &str,
        key: &str,
        recovery: bool,
    ) -> Result<ModuleStaticNativeActivationReceipt, InstallExecutionError> {
        let p = &self.payload;
        let evidence_digest = if recovery {
            self.verified_digest_for(key, Utc::now(), true)?
        } else {
            self.verified_digest(key, Utc::now())?
        };
        if &p.target != host.target
            || &p.placement != host.placement
            || p.operations_release_id != host.tools.release.payload.release_id
        {
            return Err(error(
                "signed activation differs from the provisioned target",
            ));
        }
        let (db, tools_until) = host.connect_live_update(url).await?;
        if p.expires_at > tools_until {
            return Err(error(
                "signed activation outlives the controller authorization",
            ));
        }
        let command = ModuleStaticNativeActivationCommand {
            rollout_id: p.rollout_id,
            lease_key: p.lease_key,
            expected_generation: p.expected_generation,
            expected_observation_digest: p.observation_digest.clone(),
            node_id: p.node_id.to_string(),
            artifact_digest: p.artifact_digest.clone(),
            expires_at: p.expires_at,
            allow_degraded: p.allow_degraded,
            context: ModuleCommandContext {
                actor_id: p.actor_id,
                tenant_id: None,
                trace_id: format!(
                    "native-{}-activation:{}",
                    if recovery { "recovery" } else { "update" },
                    p.rollout_id
                ),
                correlation_id: p.rollout_id,
                idempotency_key: Uuid::new_v5(
                    &Uuid::NAMESPACE_OID,
                    format!(
                        "rustok.native.{}.activation:{evidence_digest}",
                        if recovery { "recovery" } else { "update" }
                    )
                    .as_bytes(),
                ),
            },
        };
        let authority = if recovery {
            ActivationAuthority::Recovery(command.clone())
        } else {
            ActivationAuthority::Update(command.clone())
        };
        let owner = ModuleControlPlane::new(db).static_distribution_rollout(authority, ());
        if recovery {
            owner.activate_native_recovery_serving(command).await
        } else {
            owner.activate_native_serving(command).await
        }
        .map_err(|cause| error(format!("native activation denied: {cause}")))
    }
}

enum ActivationAuthority {
    ReadOnly,
    Update(ModuleStaticNativeActivationCommand),
    Recovery(ModuleStaticNativeActivationCommand),
}

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "signed activation permits only its exact live successor".into(),
    )
}

#[async_trait::async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for ActivationAuthority {
    async fn authorize_native_activation_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeActivationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if matches!(self, Self::Update(reviewed) if reviewed == command)
            && Utc::now() < command.expires_at
        {
            Ok(())
        } else {
            Err(denied())
        }
    }
    async fn authorize_native_recovery_activation_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeActivationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if matches!(self, Self::Recovery(reviewed) if reviewed == command)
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
    fn activation_signature_binds_artifact_generation_policy_and_expiry() {
        let signer = SigningKey::from_bytes(&[27; 32]);
        let public = signer.verifying_key().to_bytes();
        let key = STANDARD.encode(public);
        let now = Utc::now();
        let digest = format!("sha256:{}", "a".repeat(64));
        let mut payload = CoreUpdateActivationPayload {
            contract: CORE_UPDATE_ACTIVATION_CONTRACT.into(),
            rollout_id: Uuid::new_v4(),
            lease_key: Uuid::new_v4(),
            expected_generation: 2,
            observation_digest: digest.clone(),
            artifact_digest: digest,
            node_id: Uuid::new_v4(),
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
            signer_key_digest: format!("sha256:{}", hex::encode(Sha256::digest(public))),
            allow_degraded: false,
            issued_at: now,
            expires_at: now + chrono::Duration::seconds(2),
        };
        let sign = |payload: CoreUpdateActivationPayload| {
            let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
            CoreUpdateActivation {
                payload,
                signature: STANDARD.encode(signer.sign(&bytes).to_bytes()),
            }
        };
        let approval = sign(payload.clone());
        assert!(approval.verified_digest(&key, now).is_ok());
        assert!(approval.verified_digest_for(&key, now, true).is_err());
        let mut recovery = payload.clone();
        recovery.contract = CORE_RECOVERY_ACTIVATION_CONTRACT.into();
        let approved = sign(recovery.clone());
        assert!(approved.verified_digest_for(&key, now, true).is_ok());
        assert!(approved.verified_digest(&key, now).is_err());
        let mut changed = approved;
        changed.payload.lease_key = Uuid::new_v4();
        assert!(changed.verified_digest_for(&key, now, true).is_err());
        recovery.allow_degraded = true;
        assert!(sign(recovery).verified_digest_for(&key, now, true).is_err());
        assert!(approval.verified_digest(&key, payload.expires_at).is_err());
        assert!(
            approval
                .verified_digest(
                    &STANDARD.encode(SigningKey::from_bytes(&[24; 32]).verifying_key().to_bytes()),
                    now,
                )
                .is_err()
        );
        for edit in [
            (|p: &mut CoreUpdateActivationPayload| p.expected_generation += 1)
                as fn(&mut CoreUpdateActivationPayload),
            |p| p.allow_degraded = true,
            |p| p.artifact_digest = format!("sha256:{}", "b".repeat(64)),
            |p| p.observation_digest = format!("sha256:{}", "c".repeat(64)),
        ] {
            let mut replaced = approval.clone();
            edit(&mut replaced.payload);
            assert!(replaced.verified_digest(&key, now).is_err());
        }
        payload.expires_at = now + chrono::Duration::seconds(6);
        assert!(sign(payload.clone()).verified_digest(&key, now).is_err());
        payload.expires_at = now + chrono::Duration::seconds(2);
        payload.contract = crate::CORE_UPDATE_SERVING_CONTRACT.into();
        assert!(sign(payload).verified_digest(&key, now).is_err());
    }
}
