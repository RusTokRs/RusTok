//! Independent authority for the exact successor's short loopback window.
use chrono::{DateTime, Utc};
use rustok_artifact_node_transport::GrpcInstallerController;
use rustok_installer::{InstallExecutionError, InstancePlacement};
use rustok_modules::{
    ModuleCommandContext, ModuleControlPlane, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutRequest,
    ModuleStaticNativeReadinessObservation, ModuleStaticNativeReadinessStatus,
    ModuleStaticNativeTrafficAuthorizationCommand, ModuleStaticNativeTrafficHandoff,
};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

use crate::{
    CoreInstallTarget, InstallerOperationsTools,
    prepared_core::{valid_digest, verify_core_supervisor_evidence},
    prepared_update::{
        connect_update_target, validate_update_endpoint, verify_update_controller,
        verify_update_instance,
    },
};

pub const CORE_UPDATE_TRAFFIC_CONTRACT: &str = "rustok.core_update_traffic";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateTrafficPayload {
    pub contract: String,
    pub observation: ModuleStaticNativeReadinessObservation,
    pub traffic_plan_digest: String,
    pub actor_id: Uuid,
    pub placement: InstancePlacement,
    pub target: CoreInstallTarget,
    pub operations_release_id: Uuid,
    pub allow_degraded: bool,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateTraffic {
    pub payload: CoreUpdateTrafficPayload,
    pub signature: String,
}

/// Independently provisioned installed instance and transport, not input
/// supplied by the signer. The owner rechecks the previously verified boot.
pub struct CoreUpdateTrafficHost<'a> {
    pub instance_root: &'a Path,
    pub placement: &'a InstancePlacement,
    pub target: &'a CoreInstallTarget,
    pub tools: InstallerOperationsTools,
    pub controller: GrpcInstallerController,
}

#[derive(Serialize)]
pub struct CoreUpdateTrafficPlanView {
    pub observation: ModuleStaticNativeReadinessObservation,
    pub traffic_plan_digest: String,
}

impl CoreUpdateTrafficHost<'_> {
    pub(super) async fn connect(
        self,
        url: &str,
    ) -> Result<(DatabaseConnection, DateTime<Utc>), InstallExecutionError> {
        validate_update_endpoint(self.target, url)?;
        verify_update_instance(self.instance_root, self.placement)?;
        // Stage and launch already verified the staged image and recovery.
        // Reuse their exact durable boot; do not read large artifacts within
        // the traffic window. Operations tools and live controller still bind.
        let tools = tokio::task::spawn_blocking(move || {
            self.tools.verify(Utc::now())?;
            Ok::<_, InstallExecutionError>(self.tools)
        })
        .await
        .map_err(|_| error("native traffic tools verification did not complete"))??;
        let until = verify_update_controller(&self.controller, &tools).await?;
        let db = connect_update_target(url, self.target).await?;
        Ok((db, until))
    }

    pub(super) async fn connect_live_update(
        self,
        url: &str,
    ) -> Result<(DatabaseConnection, DateTime<Utc>), InstallExecutionError> {
        validate_update_endpoint(self.target, url)?;
        verify_update_instance(self.instance_root, self.placement)?;
        // This bounded step only talks to live services; it does not run a
        // local operations tool. Earlier admission checked the package bytes,
        // and the controller attests its running release under installer mTLS.
        self.tools.verify_release(Utc::now())?;
        let until = verify_update_controller(&self.controller, &self.tools).await?;
        let db = connect_update_target(url, self.target).await?;
        Ok((db, until))
    }

    pub async fn inspect(
        self,
        url: &str,
        observation: &ModuleStaticNativeReadinessObservation,
    ) -> Result<CoreUpdateTrafficPlanView, InstallExecutionError> {
        let (db, _) = self.connect(url).await?;
        let plan = ModuleControlPlane::new(db)
            .static_distribution_rollout(TrafficAuthority(None), ())
            .inspect_native_traffic_plan(observation)
            .await
            .map_err(|cause| error(format!("native traffic plan unavailable: {cause}")))?;
        Ok(CoreUpdateTrafficPlanView {
            observation: plan.readiness,
            traffic_plan_digest: plan.plan_digest,
        })
    }
}

impl CoreUpdateTraffic {
    fn verified_digest(
        &self,
        key: &str,
        now: DateTime<Utc>,
    ) -> Result<String, InstallExecutionError> {
        let p = &self.payload;
        let (signer, digest) =
            verify_core_supervisor_evidence(p, key, &self.signature, "update traffic")?;
        if p.contract != CORE_UPDATE_TRAFFIC_CONTRACT
            || signer != p.signer_key_digest
            || p.actor_id.is_nil()
            || p.operations_release_id.is_nil()
            || p.issued_at > now
            || p.issued_at < p.observation.checked_at
            || p.expires_at <= now
            || p.expires_at - p.issued_at
                > chrono::Duration::seconds(
                    ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS,
                )
            || p.expires_at - p.observation.checked_at
                > chrono::Duration::seconds(ModuleStaticNativeReadinessObservation::MAX_AGE_SECONDS)
            || !valid_digest(&p.traffic_plan_digest)
            || (!p.allow_degraded && p.observation.status != ModuleStaticNativeReadinessStatus::Ok)
        {
            return Err(error(
                "invalid signed traffic plan, readiness policy or validity",
            ));
        }
        Ok(digest)
    }

    pub async fn authorize(
        &self,
        host: CoreUpdateTrafficHost<'_>,
        url: &str,
        key: &str,
    ) -> Result<ModuleStaticNativeTrafficHandoff, InstallExecutionError> {
        let p = &self.payload;
        let digest = self.verified_digest(key, Utc::now())?;
        if &p.target != host.target
            || &p.placement != host.placement
            || p.operations_release_id != host.tools.release.payload.release_id
        {
            return Err(error(
                "signed traffic approval differs from the provisioned target",
            ));
        }
        let (db, tools_until) = host.connect(url).await?;
        let id = p.observation.boot.rollout_id;
        let decision_key = Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("rustok.native.update.traffic:{digest}").as_bytes(),
        );
        let command = ModuleStaticNativeTrafficAuthorizationCommand {
            expected_plan_digest: p.traffic_plan_digest.clone(),
            readiness: p.observation.clone(),
            attestation_digest: digest,
            expires_at: p.expires_at.min(tools_until),
            context: ModuleCommandContext {
                actor_id: p.actor_id,
                tenant_id: None,
                trace_id: format!("native-update-traffic:{id}"),
                correlation_id: id,
                idempotency_key: decision_key,
            },
        };
        ModuleControlPlane::new(db)
            .static_distribution_rollout(TrafficAuthority(Some(command.clone())), ())
            .authorize_native_traffic(command.clone())
            .await
            .map_err(|cause| error(format!("native loopback traffic denied: {cause}")))?;
        Ok(ModuleStaticNativeTrafficHandoff {
            observation: command.readiness,
            decision_key,
            attestation_digest: command.attestation_digest,
            expires_at: command.expires_at,
        })
    }
}

struct TrafficAuthority(Option<ModuleStaticNativeTrafficAuthorizationCommand>);

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "signed traffic approval permits only its exact loopback window".into(),
    )
}

#[async_trait::async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for TrafficAuthority {
    async fn authorize_native_traffic_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeTrafficAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if self.0.as_ref() == Some(command) && Utc::now() < command.expires_at {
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
    use rustok_modules::ModuleStaticNativeLaunchBootReceipt;
    use sha2::{Digest, Sha256};

    #[test]
    fn traffic_signature_binds_exact_measurement_and_explicit_degraded_policy() {
        let signer = SigningKey::from_bytes(&[12; 32]);
        let public = signer.verifying_key().to_bytes();
        let key = STANDARD.encode(public);
        let now = Utc::now();
        let digest = |c: &str| format!("sha256:{}", c.repeat(64));
        let mut payload = CoreUpdateTrafficPayload {
            contract: CORE_UPDATE_TRAFFIC_CONTRACT.into(),
            observation: ModuleStaticNativeReadinessObservation {
                boot: ModuleStaticNativeLaunchBootReceipt {
                    rollout_id: Uuid::new_v4(),
                    node_id: Uuid::new_v4().to_string(),
                    dispatch_key: Uuid::new_v4(),
                    signed_evidence_digest: digest("a"),
                    artifact_digest: digest("b"),
                    process_id: 42,
                },
                worker_admission_key: Uuid::new_v4(),
                loopback_port: 8081,
                checked_at: now - chrono::Duration::seconds(2),
                status: ModuleStaticNativeReadinessStatus::Ok,
                response_digest: digest("c"),
            },
            traffic_plan_digest: digest("d"),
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
            allow_degraded: false,
            signer_key_digest: format!("sha256:{}", hex::encode(Sha256::digest(public))),
            issued_at: now - chrono::Duration::seconds(1),
            expires_at: now + chrono::Duration::seconds(5),
        };
        let sign = |payload: CoreUpdateTrafficPayload| {
            let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
            CoreUpdateTraffic {
                payload,
                signature: STANDARD.encode(signer.sign(&bytes).to_bytes()),
            }
        };
        let mut signed = sign(payload.clone());
        assert!(signed.verified_digest(&key, now).is_ok());
        signed.payload.observation.loopback_port += 1;
        assert!(signed.verified_digest(&key, now).is_err());
        payload.observation.status = ModuleStaticNativeReadinessStatus::Degraded;
        assert!(sign(payload.clone()).verified_digest(&key, now).is_err());
        payload.allow_degraded = true;
        assert!(sign(payload.clone()).verified_digest(&key, now).is_ok());
        payload.expires_at = now + chrono::Duration::seconds(11);
        assert!(sign(payload.clone()).verified_digest(&key, now).is_err());
        payload.expires_at = now;
        assert!(sign(payload.clone()).verified_digest(&key, now).is_err());
        payload.expires_at = now + chrono::Duration::seconds(5);
        payload.contract = crate::CORE_UPDATE_WORKERS_CONTRACT.into();
        assert!(sign(payload).verified_digest(&key, now).is_err());
    }
}
