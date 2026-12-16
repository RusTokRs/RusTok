//! Verify an independent Recovery switch intent against a live probe. The
//! result is preflight only: it is not a deployment token or serving lease.
use chrono::{DateTime, Utc};
use rustok_installer::{InstallExecutionError, InstancePlacement};
use rustok_modules::{
    ModuleStaticNativeIngressObservationReceipt, ModuleStaticNativeRecoveryCutoverPlan,
    inspect_native_recovery_cutover,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    CoreInstallTarget, CoreUpdateTrafficHost,
    prepared_core::{valid_digest, verify_core_supervisor_evidence},
};

pub const CORE_RECOVERY_CUTOVER_CONTRACT: &str = "rustok.core_recovery_cutover";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreRecoveryCutoverPayload {
    pub contract: String,
    pub plan_digest: String,
    pub node_id: Uuid,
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
pub struct CoreRecoveryCutover {
    pub payload: CoreRecoveryCutoverPayload,
    pub signature: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CoreRecoveryCutoverCheck {
    pub actor_id: Uuid,
    pub evidence_digest: String,
    pub plan: ModuleStaticNativeRecoveryCutoverPlan,
    pub valid_until: DateTime<Utc>,
}

pub async fn inspect_core_recovery_cutover(
    host: CoreUpdateTrafficHost<'_>,
    url: &str,
    receipt: &ModuleStaticNativeIngressObservationReceipt,
    node_id: Uuid,
) -> Result<ModuleStaticNativeRecoveryCutoverPlan, InstallExecutionError> {
    let (db, _) = host.connect_live_update(url).await?;
    inspect_native_recovery_cutover(&db, receipt, &node_id.to_string())
        .await
        .map_err(|cause| error(format!("Recovery cutover plan unavailable: {cause}")))
}

impl CoreRecoveryCutover {
    pub async fn check(
        &self,
        host: CoreUpdateTrafficHost<'_>,
        url: &str,
        receipt: &ModuleStaticNativeIngressObservationReceipt,
        key: &str,
    ) -> Result<CoreRecoveryCutoverCheck, InstallExecutionError> {
        let p = &self.payload;
        let (signer, evidence_digest) =
            verify_core_supervisor_evidence(p, key, &self.signature, "Recovery cutover")?;
        let now = Utc::now();
        if p.contract != CORE_RECOVERY_CUTOVER_CONTRACT
            || signer != p.signer_key_digest
            || !valid_digest(&p.plan_digest)
            || p.node_id.is_nil()
            || p.actor_id.is_nil()
            || p.issued_at < receipt.recorded_at
            || p.issued_at > now
            || p.expires_at <= now
            || p.expires_at > receipt.valid_until
            || &p.target != host.target
            || &p.placement != host.placement
            || p.operations_release_id != host.tools.release.payload.release_id
        {
            return Err(error("invalid or stale Recovery cutover intent"));
        }
        let (db, tools_until) = host.connect_live_update(url).await?;
        let plan = inspect_native_recovery_cutover(&db, receipt, &p.node_id.to_string())
            .await
            .map_err(|cause| error(format!("Recovery cutover plan unavailable: {cause}")))?;
        if p.plan_digest != plan.plan_digest
            || p.expires_at > plan.valid_until
            || p.expires_at > tools_until
            || p.expires_at <= Utc::now()
        {
            return Err(error(
                "Recovery cutover intent differs from its live plan or deadline",
            ));
        }
        Ok(CoreRecoveryCutoverCheck {
            actor_id: p.actor_id,
            evidence_digest,
            plan,
            valid_until: p.expires_at,
        })
    }
}

fn error(message: impl Into<String>) -> InstallExecutionError {
    InstallExecutionError::new(message)
}
