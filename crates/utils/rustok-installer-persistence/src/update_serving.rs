//! Independently approved, renewable serving on an already observed bridge.
use chrono::{DateTime, Utc};
use rustok_installer::{InstallExecutionError, InstancePlacement};
use rustok_modules::{
    ModuleCommandContext, ModuleControlPlane, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutRequest,
    ModuleStaticNativeIngressObservationReceipt, ModuleStaticNativeServingAuthorizationCommand,
    ModuleStaticNativeServingHandoff, ModuleStaticNativeServingPlan,
};
use sea_orm::DatabaseTransaction;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    CoreInstallTarget, CoreUpdateTrafficHost,
    prepared_core::{valid_digest, verify_core_supervisor_evidence},
};

pub const CORE_UPDATE_SERVING_CONTRACT: &str = "rustok.core_update_serving";
pub const CORE_RECOVERY_SERVING_CONTRACT: &str = "rustok.core_recovery_serving";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateServingPayload {
    pub contract: String,
    pub receipt: ModuleStaticNativeIngressObservationReceipt,
    pub node_id: Uuid,
    pub actor_id: Uuid,
    pub placement: InstancePlacement,
    pub target: CoreInstallTarget,
    pub operations_release_id: Uuid,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub authorized_until: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateServing {
    pub payload: CoreUpdateServingPayload,
    pub signature: String,
}

/// Recovery serving is not a read-only cutover check or an Update approval.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreRecoveryServingPayload {
    pub contract: String,
    pub receipt: ModuleStaticNativeIngressObservationReceipt,
    pub expected_cutover_plan_digest: String,
    pub node_id: Uuid,
    pub actor_id: Uuid,
    pub placement: InstancePlacement,
    pub target: CoreInstallTarget,
    pub operations_release_id: Uuid,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub authorized_until: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreRecoveryServing {
    pub payload: CoreRecoveryServingPayload,
    pub signature: String,
}

pub async fn inspect_core_update_serving(
    host: CoreUpdateTrafficHost<'_>,
    url: &str,
    receipt: &ModuleStaticNativeIngressObservationReceipt,
    node_id: Uuid,
) -> Result<ModuleStaticNativeServingPlan, InstallExecutionError> {
    let (db, _) = host.connect_live_update(url).await?;
    ModuleControlPlane::new(db)
        .static_distribution_rollout(ServingAuthority::ReadOnly, ())
        .inspect_native_serving_plan(receipt, &node_id.to_string())
        .await
        .map_err(|cause| error(format!("native serving plan unavailable: {cause}")))
}

impl CoreUpdateServing {
    fn verified_digest(
        &self,
        key: &str,
        now: DateTime<Utc>,
    ) -> Result<String, InstallExecutionError> {
        let p = &self.payload;
        let (signer, digest) =
            verify_core_supervisor_evidence(p, key, &self.signature, "update serving")?;
        if p.contract != CORE_UPDATE_SERVING_CONTRACT
            || signer != p.signer_key_digest
            || p.node_id.is_nil()
            || p.actor_id.is_nil()
            || p.operations_release_id.is_nil()
            || [
                p.receipt.rollout_id,
                p.receipt.publication_key,
                p.receipt.dispatch_key,
            ]
            .iter()
            .any(Uuid::is_nil)
            || !valid_digest(&p.receipt.evidence_digest)
            || p.issued_at < p.receipt.recorded_at
            || p.issued_at > now
            || p.receipt.valid_until <= now
            || p.authorized_until <= now
            || p.authorized_until - p.issued_at
                > chrono::Duration::seconds(
                    ModuleStaticNativeServingAuthorizationCommand::MAX_AUTHORIZATION_SECONDS,
                )
        {
            return Err(error(
                "invalid signed serving receipt, operator or validity",
            ));
        }
        Ok(digest)
    }

    pub async fn authorize(
        &self,
        host: CoreUpdateTrafficHost<'_>,
        url: &str,
        key: &str,
    ) -> Result<ModuleStaticNativeServingHandoff, InstallExecutionError> {
        let p = &self.payload;
        let evidence_digest = self.verified_digest(key, Utc::now())?;
        if &p.target != host.target
            || &p.placement != host.placement
            || p.operations_release_id != host.tools.release.payload.release_id
        {
            return Err(error(
                "signed serving approval differs from the provisioned target",
            ));
        }
        let (db, tools_until) = host.connect_live_update(url).await?;
        let node = p.node_id.to_string();
        let live = ModuleControlPlane::new(db.clone())
            .static_distribution_rollout(ServingAuthority::ReadOnly, ())
            .inspect_native_serving_plan(&p.receipt, &node)
            .await
            .map_err(|cause| error(format!("native serving plan unavailable: {cause}")))?;
        let rollout = p.receipt.rollout_id;
        let lease_key = Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("rustok.native.update.serving:{evidence_digest}").as_bytes(),
        );
        let authorized_until =
            DateTime::from_timestamp_micros(p.authorized_until.min(tools_until).timestamp_micros())
                .ok_or_else(|| error("invalid native serving authorization deadline"))?;
        let command = ModuleStaticNativeServingAuthorizationCommand {
            ingress: p.receipt.clone(),
            executor_id: live.executor_id,
            node_id: node,
            evidence_digest,
            authorized_until,
            context: ModuleCommandContext {
                actor_id: p.actor_id,
                tenant_id: None,
                trace_id: format!("native-update-serving:{rollout}"),
                correlation_id: rollout,
                idempotency_key: lease_key,
            },
        };
        let lease = ModuleControlPlane::new(db)
            .static_distribution_rollout(ServingAuthority::Update(command.clone()), ())
            .authorize_native_serving(command)
            .await
            .map_err(|cause| error(format!("native serving authorization denied: {cause}")))?;
        Ok(ModuleStaticNativeServingHandoff {
            receipt: p.receipt.clone(),
            lease_key: lease.lease_key,
            initial_expires_at: lease.expires_at,
        })
    }
}

impl CoreRecoveryServing {
    fn verified_digest(
        &self,
        key: &str,
        now: DateTime<Utc>,
    ) -> Result<String, InstallExecutionError> {
        let p = &self.payload;
        let (signer, digest) =
            verify_core_supervisor_evidence(p, key, &self.signature, "Recovery serving")?;
        if p.contract != CORE_RECOVERY_SERVING_CONTRACT
            || signer != p.signer_key_digest
            || [
                p.node_id,
                p.actor_id,
                p.operations_release_id,
                p.receipt.rollout_id,
                p.receipt.publication_key,
                p.receipt.dispatch_key,
            ]
            .iter()
            .any(Uuid::is_nil)
            || !valid_digest(&p.expected_cutover_plan_digest)
            || !valid_digest(&p.receipt.evidence_digest)
            || p.issued_at < p.receipt.recorded_at
            || p.issued_at > now
            || p.receipt.valid_until <= now
            || p.authorized_until <= now
            || p.authorized_until - p.issued_at
                > chrono::Duration::seconds(
                    ModuleStaticNativeServingAuthorizationCommand::MAX_AUTHORIZATION_SECONDS,
                )
        {
            return Err(error(
                "invalid signed Recovery serving plan, operator or validity",
            ));
        }
        Ok(digest)
    }

    pub async fn authorize(
        &self,
        host: CoreUpdateTrafficHost<'_>,
        url: &str,
        key: &str,
    ) -> Result<ModuleStaticNativeServingHandoff, InstallExecutionError> {
        let p = &self.payload;
        let evidence_digest = self.verified_digest(key, Utc::now())?;
        if &p.target != host.target
            || &p.placement != host.placement
            || p.operations_release_id != host.tools.release.payload.release_id
        {
            return Err(error(
                "signed Recovery serving approval differs from the provisioned target",
            ));
        }
        let (db, tools_until) = host.connect_live_update(url).await?;
        let node = p.node_id.to_string();
        let live = rustok_modules::inspect_native_recovery_cutover(&db, &p.receipt, &node)
            .await
            .map_err(|cause| error(format!("Recovery serving plan unavailable: {cause}")))?;
        if live.plan_digest != p.expected_cutover_plan_digest {
            return Err(error("signed Recovery serving plan is no longer current"));
        }
        let rollout = p.receipt.rollout_id;
        let lease_key = Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("rustok.native.recovery.serving:{evidence_digest}").as_bytes(),
        );
        let authorized_until =
            DateTime::from_timestamp_micros(p.authorized_until.min(tools_until).timestamp_micros())
                .ok_or_else(|| error("invalid Recovery serving authorization deadline"))?;
        let command = ModuleStaticNativeServingAuthorizationCommand {
            ingress: p.receipt.clone(),
            executor_id: live.executor_id,
            node_id: node,
            evidence_digest,
            authorized_until,
            context: ModuleCommandContext {
                actor_id: p.actor_id,
                tenant_id: None,
                trace_id: format!("native-recovery-serving:{rollout}"),
                correlation_id: rollout,
                idempotency_key: lease_key,
            },
        };
        let lease = ModuleControlPlane::new(db)
            .static_distribution_rollout(
                ServingAuthority::Recovery {
                    command: command.clone(),
                    plan: p.expected_cutover_plan_digest.clone(),
                },
                (),
            )
            .authorize_native_recovery_serving(command, &p.expected_cutover_plan_digest)
            .await
            .map_err(|cause| error(format!("Recovery serving authorization denied: {cause}")))?;
        Ok(ModuleStaticNativeServingHandoff {
            receipt: p.receipt.clone(),
            lease_key: lease.lease_key,
            initial_expires_at: lease.expires_at,
        })
    }
}

enum ServingAuthority {
    ReadOnly,
    Update(ModuleStaticNativeServingAuthorizationCommand),
    Recovery {
        command: ModuleStaticNativeServingAuthorizationCommand,
        plan: String,
    },
}

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "signed serving approval permits only its exact renewable window".into(),
    )
}

#[async_trait::async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for ServingAuthority {
    async fn authorize_native_serving_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeServingAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if matches!(self, Self::Update(reviewed) if reviewed == command)
            && Utc::now() < command.authorized_until
        {
            Ok(())
        } else {
            Err(denied())
        }
    }
    async fn authorize_native_recovery_serving_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeServingAuthorizationCommand,
        expected_cutover_plan_digest: &str,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if matches!(self, Self::Recovery { command: reviewed, plan } if reviewed == command && plan == expected_cutover_plan_digest)
            && Utc::now() < command.authorized_until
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
    fn serving_signature_binds_exact_receipt_and_its_independent_horizon() {
        let signer = SigningKey::from_bytes(&[24; 32]);
        let public = signer.verifying_key().to_bytes();
        let key = STANDARD.encode(public);
        let now = Utc::now();
        let mut payload = CoreUpdateServingPayload {
            contract: CORE_UPDATE_SERVING_CONTRACT.into(),
            receipt: ModuleStaticNativeIngressObservationReceipt {
                rollout_id: Uuid::new_v4(),
                publication_key: Uuid::new_v4(),
                dispatch_key: Uuid::new_v4(),
                evidence_digest: format!("sha256:{}", "a".repeat(64)),
                recorded_at: now - chrono::Duration::seconds(1),
                valid_until: now + chrono::Duration::seconds(3),
            },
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
            issued_at: now,
            authorized_until: now + chrono::Duration::seconds(180),
        };
        let sign = |payload: CoreUpdateServingPayload| {
            let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
            CoreUpdateServing {
                payload,
                signature: STANDARD.encode(signer.sign(&bytes).to_bytes()),
            }
        };
        let mut recovery = CoreRecoveryServingPayload {
            contract: CORE_RECOVERY_SERVING_CONTRACT.into(),
            receipt: payload.receipt.clone(),
            expected_cutover_plan_digest: format!("sha256:{}", "c".repeat(64)),
            node_id: payload.node_id,
            actor_id: payload.actor_id,
            placement: payload.placement.clone(),
            target: payload.target.clone(),
            operations_release_id: payload.operations_release_id,
            signer_key_digest: payload.signer_key_digest.clone(),
            issued_at: payload.issued_at,
            authorized_until: payload.authorized_until,
        };
        let sign_recovery = |payload: CoreRecoveryServingPayload| {
            let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
            CoreRecoveryServing {
                payload,
                signature: STANDARD.encode(signer.sign(&bytes).to_bytes()),
            }
        };
        let mut approval = sign_recovery(recovery.clone());
        assert!(approval.verified_digest(&key, now).is_ok());
        approval.payload.expected_cutover_plan_digest = format!("sha256:{}", "d".repeat(64));
        assert!(approval.verified_digest(&key, now).is_err());
        recovery.contract = CORE_UPDATE_SERVING_CONTRACT.into();
        assert!(sign_recovery(recovery).verified_digest(&key, now).is_err());
        let mut signed = sign(payload.clone());
        assert!(signed.verified_digest(&key, now).is_ok());
        signed.payload.receipt.dispatch_key = Uuid::new_v4();
        assert!(signed.verified_digest(&key, now).is_err());
        let mut signed = sign(payload.clone());
        signed.payload.node_id = Uuid::new_v4();
        assert!(signed.verified_digest(&key, now).is_err());
        assert!(
            sign(payload.clone())
                .verified_digest(&key, payload.receipt.valid_until)
                .is_err()
        );
        payload.authorized_until = now + chrono::Duration::seconds(301);
        assert!(sign(payload.clone()).verified_digest(&key, now).is_err());
        payload.authorized_until = now + chrono::Duration::seconds(180);
        payload.contract = crate::CORE_UPDATE_INGRESS_CONTRACT.into();
        assert!(sign(payload).verified_digest(&key, now).is_err());
    }
}
