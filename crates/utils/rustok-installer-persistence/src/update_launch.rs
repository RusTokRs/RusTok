//! Installer-side authorization of a paused successor, after a durable exit.
use std::{io::Read, path::Path};

use chrono::{DateTime, Utc};
use rustok_installer::InstallExecutionError;
use rustok_modules::{
    ModuleCommandContext, ModuleControlPlane, ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutRequest,
    ModuleStaticNativeLaunchAuthorizationCommand, ModuleStaticNativeLaunchPlan,
};
use rustok_runtime::NativeUpdateLaunchHandoff;
use sea_orm::DatabaseTransaction;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    CoreUpdateHost, CoreUpdateLaunch, CoreUpdateLaunchTrust,
    prepared_update::{NativeUpdateHostEvidence, verify_native_update_host},
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct CoreUpdateLaunchPlanView {
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub distribution_release_id: Uuid,
    pub node_id: Uuid,
    pub policy_revision: String,
    pub launch_plan_digest: String,
    pub drain_evidence_digest: String,
    pub drain_dispatch_key: Uuid,
    pub artifact_digest: String,
}

impl CoreUpdateLaunchPlanView {
    pub(super) fn from_owner(plan: ModuleStaticNativeLaunchPlan, node_id: Uuid) -> Self {
        Self {
            rollout_id: plan.candidate.rollout_id,
            predecessor_rollout_id: plan.predecessor.rollout_id,
            distribution_release_id: plan.candidate.distribution_release_id,
            node_id,
            policy_revision: plan.candidate.policy_revision,
            launch_plan_digest: plan.launch_plan_digest,
            drain_evidence_digest: plan.drain_receipt.evidence_digest,
            drain_dispatch_key: plan.drain_receipt.idempotency_key,
            artifact_digest: plan.candidate_artifact_digest,
        }
    }
}

pub async fn authorize_core_update_launch_file(
    host: CoreUpdateHost<'_>,
    database_url: &str,
    launch_file: &Path,
    schema_evidence_file: &Path,
) -> Result<NativeUpdateLaunchHandoff, InstallExecutionError> {
    authorize_launch_file(host, database_url, launch_file, schema_evidence_file, false).await
}

pub async fn authorize_core_recovery_launch_file(
    host: CoreUpdateHost<'_>,
    database_url: &str,
    launch_file: &Path,
    schema_evidence_file: &Path,
) -> Result<NativeUpdateLaunchHandoff, InstallExecutionError> {
    authorize_launch_file(host, database_url, launch_file, schema_evidence_file, true).await
}

async fn authorize_launch_file(
    host: CoreUpdateHost<'_>,
    database_url: &str,
    launch_file: &Path,
    schema_evidence_file: &Path,
    recovery: bool,
) -> Result<NativeUpdateLaunchHandoff, InstallExecutionError> {
    let (launch, launch_file_digest) = load_launch_document(launch_file)?;
    let p = &launch.payload;
    let key = host.supervisor_public_key;
    let signed = if recovery {
        launch.verify_recovery_signature(key)?
    } else {
        launch.verify_trusted_signature(key)?
    };
    if !schema_evidence_file.is_absolute()
        || p.node_id.is_nil()
        || p.rollout_id.is_nil()
        || p.predecessor_rollout_id.is_nil()
        || p.actor_id.is_nil()
    {
        return Err(error(
            "native launch needs exact signed identities and schema evidence",
        ));
    }
    let schema_path = schema_evidence_file.to_owned();
    let schema_digest = p.schema_evidence_digest.clone();
    tokio::task::spawn_blocking(move || {
        rustok_runtime::verify_native_artifact_digest(&schema_path, &schema_digest)
    })
    .await
    .map_err(|_| error("native launch schema verification did not complete"))?
    .map_err(|_| error("native launch schema evidence does not match its signed digest"))?;
    let ops = host.tools.release.payload.release_id;
    let (db, tools_until) = verify_native_update_host(
        host,
        database_url,
        NativeUpdateHostEvidence {
            target: &p.target,
            placement: &p.placement,
            operations_release_id: p.operations_release_id,
            artifact_digest: &p.artifact_digest,
            recovery_backup_digest: &p.recovery_evidence_digest,
        },
    )
    .await?;

    // Inspection here does not mint or dispatch authority. The owner
    // rederives the same digest in the authorizing transaction below.
    let read = ModuleControlPlane::new(db.clone())
        .static_distribution_rollout(LaunchAuthority::default(), ());
    let node = p.node_id.to_string();
    let plan = if recovery {
        read.inspect_native_recovery_launch_plan(p.rollout_id, &node)
            .await
    } else {
        read.inspect_native_launch_plan(p.rollout_id, &node).await
    }
    .map_err(|cause| {
        error(format!(
            "native launch requires a current confirmed stop: {cause}"
        ))
    })?;
    let trust = CoreUpdateLaunchTrust {
        supervisor_public_key: key,
        placement: &p.placement,
        target: &p.target,
        operations_release_id: ops,
    };
    let context = launch_context(p.actor_id, p.rollout_id, &signed);
    let mut command = if recovery {
        launch.verify_for_recovery_launch(trust, &plan, context)?
    } else {
        launch.verify_for_launch(trust, &plan, context)?
    };
    command.expires_at = command.expires_at.min(tools_until);
    let owner = ModuleControlPlane::new(db).static_distribution_rollout(
        LaunchAuthority {
            decision: Some((command.clone(), p.issued_at, recovery)),
        },
        (),
    );
    if recovery {
        owner
            .authorize_native_recovery_launch(command.clone())
            .await
    } else {
        owner.authorize_native_launch(command.clone()).await
    }
    .map_err(|cause| error(format!("native successor launch refused: {cause}")))?;
    Ok(NativeUpdateLaunchHandoff {
        rollout_id: p.rollout_id,
        predecessor_rollout_id: p.predecessor_rollout_id,
        node_id: p.node_id,
        operations_release_id: p.operations_release_id,
        drain_evidence_digest: p.drain_evidence_digest.clone(),
        signed_evidence_digest: signed,
        launch_file_digest,
        expires_unix_ms: command.expires_at.timestamp_millis(),
    })
}

fn load_launch_document(path: &Path) -> Result<(CoreUpdateLaunch, String), InstallExecutionError> {
    const MAX_BYTES: u64 = 64 * 1024;
    let invalid = || error("native launch evidence must be a bounded absolute regular file");
    if !path.is_absolute()
        || !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| invalid())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    Ok((
        serde_json::from_slice(&bytes).map_err(|_| invalid())?,
        format!("sha256:{}", hex::encode(Sha256::digest(&bytes))),
    ))
}

fn launch_context(actor: Uuid, rollout: Uuid, digest: &str) -> ModuleCommandContext {
    let operation = Uuid::new_v5(
        &Uuid::NAMESPACE_OID,
        format!("rustok.native.update.launch:{digest}").as_bytes(),
    );
    ModuleCommandContext {
        actor_id: actor,
        tenant_id: None,
        trace_id: format!("native-update-launch:{rollout}"),
        correlation_id: rollout,
        idempotency_key: operation,
    }
}

#[derive(Default)]
struct LaunchAuthority {
    decision: Option<(
        ModuleStaticNativeLaunchAuthorizationCommand,
        DateTime<Utc>,
        bool,
    )>,
}

impl LaunchAuthority {
    fn authorize_exact(
        &self,
        command: &ModuleStaticNativeLaunchAuthorizationCommand,
        recovery: bool,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        let now = Utc::now();
        self.decision
            .as_ref()
            .filter(|(expected, issued, is_recovery)| {
                recovery == *is_recovery
                    && command == expected
                    && *issued <= now
                    && now < expected.expires_at
            })
            .map(|_| ())
            .ok_or_else(denied)
    }
}

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "signed successor approval permits only its exact paused launch".into(),
    )
}

#[async_trait::async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for LaunchAuthority {
    async fn authorize_native_launch_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeLaunchAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        self.authorize_exact(command, false)
    }

    async fn authorize_native_recovery_launch_intent(
        &self,
        _: &DatabaseTransaction,
        command: &ModuleStaticNativeLaunchAuthorizationCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        self.authorize_exact(command, true)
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

    #[test]
    fn retry_context_is_stable_for_one_signed_document() {
        let actor = Uuid::new_v4();
        let rollout = Uuid::new_v4();
        let first = launch_context(actor, rollout, "sha256:test-a");
        assert_eq!(first, launch_context(actor, rollout, "sha256:test-a"));
        assert_ne!(
            first.idempotency_key,
            launch_context(actor, rollout, "sha256:test-b").idempotency_key
        );
        assert_eq!(first.actor_id, actor);
        assert_eq!(first.correlation_id, rollout);
        assert!(first.tenant_id.is_none());
    }
}
