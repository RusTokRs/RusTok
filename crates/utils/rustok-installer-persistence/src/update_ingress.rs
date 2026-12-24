//! Independently signed short publication, after the same PID consumes V.
use chrono::{DateTime, Utc};
use rustok_installer::{InstallExecutionError, InstancePlacement};
use rustok_modules::{
    ModuleCommandContext, ModuleControlPlane, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutRequest,
    ModuleStaticNativeIngressAuthorizationCommand, ModuleStaticNativeIngressHandoff,
    ModuleStaticNativeIngressRequest, ModuleStaticNativeTrafficAuthorizationCommand,
};
use sea_orm::DatabaseTransaction;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    CoreInstallTarget, CoreUpdateTrafficHost,
    prepared_core::{valid_digest, verify_core_supervisor_evidence},
};

pub const CORE_UPDATE_INGRESS_CONTRACT: &str = "rustok.core_update_ingress";
pub const CORE_RECOVERY_INGRESS_CONTRACT: &str = "rustok.core_recovery_ingress";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateIngressPayload {
    pub contract: String,
    pub request: ModuleStaticNativeIngressRequest,
    pub ingress_plan_digest: String,
    pub actor_id: Uuid,
    pub placement: InstancePlacement,
    pub target: CoreInstallTarget,
    pub operations_release_id: Uuid,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateIngress {
    pub payload: CoreUpdateIngressPayload,
    pub signature: String,
}

#[derive(Serialize)]
pub struct CoreUpdateIngressPlanView {
    pub request: ModuleStaticNativeIngressRequest,
    pub ingress_plan_digest: String,
}

pub async fn inspect_core_update_ingress(
    host: CoreUpdateTrafficHost<'_>,
    url: &str,
    request: &ModuleStaticNativeIngressRequest,
) -> Result<CoreUpdateIngressPlanView, InstallExecutionError> {
    inspect_core_ingress(host, url, request, false).await
}

pub async fn inspect_core_recovery_ingress(
    host: CoreUpdateTrafficHost<'_>,
    url: &str,
    request: &ModuleStaticNativeIngressRequest,
) -> Result<CoreUpdateIngressPlanView, InstallExecutionError> {
    inspect_core_ingress(host, url, request, true).await
}

async fn inspect_core_ingress(
    host: CoreUpdateTrafficHost<'_>,
    url: &str,
    request: &ModuleStaticNativeIngressRequest,
    recovery: bool,
) -> Result<CoreUpdateIngressPlanView, InstallExecutionError> {
    validate_request(request, Utc::now())?;
    let (db, _) = host.connect_live_update(url).await?;
    let owner = ModuleControlPlane::new(db)
        .static_distribution_rollout(IngressAuthority(None, recovery), ());
    let plan = if recovery {
        owner.inspect_native_recovery_ingress_plan(request).await
    } else {
        owner
            .inspect_native_ingress_plan(&request.traffic, request.ingress_port)
            .await
    }
    .map_err(|cause| error(format!("native ingress plan unavailable: {cause}")))?;
    validate_request(request, Utc::now())?;
    Ok(CoreUpdateIngressPlanView {
        request: request.clone(),
        ingress_plan_digest: plan.plan_digest,
    })
}

impl CoreUpdateIngress {
    fn verified_digest(
        &self,
        key: &str,
        now: DateTime<Utc>,
        recovery: bool,
    ) -> Result<String, InstallExecutionError> {
        let p = &self.payload;
        let (contract, description) = if recovery {
            (CORE_RECOVERY_INGRESS_CONTRACT, "Recovery ingress")
        } else {
            (CORE_UPDATE_INGRESS_CONTRACT, "update ingress")
        };
        let (signer, digest) =
            verify_core_supervisor_evidence(p, key, &self.signature, description)?;
        validate_request(&p.request, now)?;
        if p.contract != contract
            || signer != p.signer_key_digest
            || p.actor_id.is_nil()
            || p.operations_release_id.is_nil()
            || p.issued_at > now
            || p.expires_at <= now
            || p.expires_at > p.request.traffic_expires_at
            || p.expires_at - p.issued_at
                > chrono::Duration::seconds(
                    ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS,
                )
            || !valid_digest(&p.ingress_plan_digest)
        {
            return Err(error("invalid signed ingress plan, publisher or validity"));
        }
        Ok(digest)
    }

    pub async fn authorize(
        &self,
        host: CoreUpdateTrafficHost<'_>,
        url: &str,
        key: &str,
    ) -> Result<ModuleStaticNativeIngressHandoff, InstallExecutionError> {
        self.authorize_for(host, url, key, false).await
    }

    // The Modules owner opens and fences its own authorization transaction.
    pub async fn authorize_recovery(
        &self,
        host: CoreUpdateTrafficHost<'_>,
        url: &str,
        key: &str,
    ) -> Result<ModuleStaticNativeIngressHandoff, InstallExecutionError> {
        self.authorize_for(host, url, key, true).await
    }

    async fn authorize_for(
        &self,
        host: CoreUpdateTrafficHost<'_>,
        url: &str,
        key: &str,
        recovery: bool,
    ) -> Result<ModuleStaticNativeIngressHandoff, InstallExecutionError> {
        let p = &self.payload;
        let evidence_digest = self.verified_digest(key, Utc::now(), recovery)?;
        if &p.target != host.target
            || &p.placement != host.placement
            || p.operations_release_id != host.tools.release.payload.release_id
        {
            return Err(error(
                "signed ingress approval differs from the provisioned target",
            ));
        }
        let (db, tools_until) = host.connect_live_update(url).await?;
        let rollout = p.request.traffic.boot.rollout_id;
        let purpose = if recovery { "recovery" } else { "update" };
        let publication_key = Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("rustok.native.{purpose}.ingress:{evidence_digest}").as_bytes(),
        );
        // PostgreSQL represents the parent traffic expiry in microseconds.
        // Round down before submission so signing the exact parent deadline
        // cannot appear to extend that window by a fractional microsecond.
        let expires_at = publication_expiry(p.expires_at.min(tools_until))?;
        let command = ModuleStaticNativeIngressAuthorizationCommand {
            traffic: p.request.traffic.clone(),
            ingress_port: p.request.ingress_port,
            expected_plan_digest: p.ingress_plan_digest.clone(),
            evidence_digest,
            expires_at,
            context: ModuleCommandContext {
                actor_id: p.actor_id,
                tenant_id: None,
                trace_id: format!("native-{purpose}-ingress:{rollout}"),
                correlation_id: rollout,
                idempotency_key: publication_key,
            },
        };
        let owner = ModuleControlPlane::new(db)
            .static_distribution_rollout(IngressAuthority(Some(command.clone()), recovery), ());
        if recovery {
            owner
                .authorize_native_recovery_ingress(command, p.request.traffic_expires_at)
                .await
        } else {
            owner.authorize_native_ingress(command).await
        }
        .map_err(|cause| error(format!("native ingress publication denied: {cause}")))?;
        Ok(ModuleStaticNativeIngressHandoff {
            request: p.request.clone(),
            publication_key,
            expires_at,
        })
    }
}

fn validate_request(
    request: &ModuleStaticNativeIngressRequest,
    now: DateTime<Utc>,
) -> Result<(), InstallExecutionError> {
    if request.ingress_port == 0
        || request.ingress_port == request.traffic.loopback_port
        || request.traffic_expires_at <= now
        || request.traffic_expires_at - now
            > chrono::Duration::seconds(
                ModuleStaticNativeTrafficAuthorizationCommand::MAX_WINDOW_SECONDS,
            )
    {
        return Err(error(
            "native ingress requires a distinct loopback port and live traffic window",
        ));
    }
    Ok(())
}

fn publication_expiry(until: DateTime<Utc>) -> Result<DateTime<Utc>, InstallExecutionError> {
    DateTime::from_timestamp_micros(until.timestamp_micros())
        .ok_or_else(|| error("invalid native ingress publication deadline"))
}

struct IngressAuthority(Option<ModuleStaticNativeIngressAuthorizationCommand>, bool);

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "signed ingress approval permits only its exact temporary publication".into(),
    )
}

#[async_trait::async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for IngressAuthority {
    async fn authorize_native_ingress_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeIngressAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if !self.1 && self.0.as_ref() == Some(command) && Utc::now() < command.expires_at {
            Ok(())
        } else {
            Err(denied())
        }
    }
    async fn authorize_native_recovery_ingress_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeIngressAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if self.1 && self.0.as_ref() == Some(command) && Utc::now() < command.expires_at {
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
    use rustok_modules::{ModuleStaticNativeLaunchBootReceipt, ModuleStaticNativeTrafficCommand};
    use sha2::{Digest, Sha256};

    #[test]
    fn ingress_signature_binds_exact_ports_pid_and_prior_window() {
        let exact = DateTime::from_timestamp(1_790_000_000, 7_999).unwrap();
        let stored = publication_expiry(exact).unwrap();
        assert_eq!(stored.timestamp_subsec_nanos(), 7_000);
        assert!(stored <= exact);
        let signer = SigningKey::from_bytes(&[17; 32]);
        let public = signer.verifying_key().to_bytes();
        let key = STANDARD.encode(public);
        let now = Utc::now();
        let digest = |d: &str| format!("sha256:{}", d.repeat(64));
        let mut payload = CoreUpdateIngressPayload {
            contract: CORE_UPDATE_INGRESS_CONTRACT.into(),
            request: ModuleStaticNativeIngressRequest {
                traffic: ModuleStaticNativeTrafficCommand {
                    boot: ModuleStaticNativeLaunchBootReceipt {
                        rollout_id: Uuid::new_v4(),
                        node_id: Uuid::new_v4().to_string(),
                        dispatch_key: Uuid::new_v4(),
                        signed_evidence_digest: digest("a"),
                        artifact_digest: digest("b"),
                        process_id: 91,
                    },
                    worker_admission_key: Uuid::new_v4(),
                    decision_key: Uuid::new_v4(),
                    attestation_digest: digest("c"),
                    loopback_port: 5100,
                },
                ingress_port: 5101,
                traffic_expires_at: now + chrono::Duration::seconds(6),
            },
            ingress_plan_digest: digest("d"),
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
            expires_at: now + chrono::Duration::seconds(4),
        };
        let sign = |payload: CoreUpdateIngressPayload| {
            let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
            CoreUpdateIngress {
                payload,
                signature: STANDARD.encode(signer.sign(&bytes).to_bytes()),
            }
        };
        assert!(
            sign(payload.clone())
                .verified_digest(&key, now, true)
                .is_err()
        );
        let mut recovery = payload.clone();
        recovery.contract = CORE_RECOVERY_INGRESS_CONTRACT.into();
        assert!(
            sign(recovery.clone())
                .verified_digest(&key, now, true)
                .is_ok()
        );
        assert!(
            sign(recovery.clone())
                .verified_digest(&key, now, false)
                .is_err()
        );
        recovery.expires_at = recovery.request.traffic_expires_at + chrono::Duration::seconds(1);
        assert!(sign(recovery).verified_digest(&key, now, true).is_err());
        let mut signed = sign(payload.clone());
        assert!(signed.verified_digest(&key, now, false).is_ok());
        signed.payload.request.traffic.boot.process_id += 1;
        assert!(signed.verified_digest(&key, now, false).is_err());
        let mut signed = sign(payload.clone());
        signed.payload.request.ingress_port += 1;
        assert!(signed.verified_digest(&key, now, false).is_err());
        payload.expires_at = now + chrono::Duration::seconds(7);
        assert!(
            sign(payload.clone())
                .verified_digest(&key, now, false)
                .is_err()
        );
        payload.expires_at = now + chrono::Duration::seconds(4);
        payload.request.ingress_port = payload.request.traffic.loopback_port;
        assert!(
            sign(payload.clone())
                .verified_digest(&key, now, false)
                .is_err()
        );
        payload.request.ingress_port += 1;
        payload.contract = crate::CORE_UPDATE_TRAFFIC_CONTRACT.into();
        assert!(sign(payload).verified_digest(&key, now, false).is_err());
    }
}
