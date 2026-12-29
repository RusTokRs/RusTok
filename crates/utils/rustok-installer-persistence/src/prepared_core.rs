//! Existing-target Core bootstrap backed by independently signed recovery evidence.

use std::{path::PathBuf, sync::Arc, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, VerifyingKey};
use rustok_artifact_node_transport::GrpcInstallerController;
use rustok_installer::{
    InstallComposition, InstallDeploymentPort, InstallDistributionBinding,
    InstallDistributionDeployment, InstallDistributionDeploymentRequest,
    InstallDistributionPreparation, InstallDistributionPreparationRequest, InstallExecutionError,
    InstallRole, InstallTopologyMode, InstancePlacement,
};
use rustok_modules::{
    ModuleCommandContext, ModuleControlPlane, ModuleStaticDistributionAssignment,
    ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRelease,
    ModuleStaticDistributionRole, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutRequest,
    ModuleStaticDistributionRolloutStatus, ModuleStaticDistributionTopologyResolveError,
    ModuleStaticDistributionTopologyResolver, ModuleStaticDistributionTopologySnapshot,
    ModuleStaticNativeLaunchAuthorizationCommand, ModuleStaticNativeLaunchPlan,
    VerifiedOperationsToolRelease, module_static_distribution_topology_digest,
};
use sea_orm::{
    AccessMode, ConnectOptions, ConnectionTrait, Database, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, IsolationLevel, Statement, TransactionTrait,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::{
    sync::Mutex,
    time::{sleep, timeout},
};
use uuid::Uuid;

use crate::{
    InstallerDeployment, InstallerOperationsTools, bind_install_rollout_command,
    observe_install_distribution_deployment, submit_install_distribution_rollout,
};

pub const CORE_INSTALL_PREPARATION_CONTRACT: &str = "rustok.core_install_preparation";
pub const CORE_UPDATE_LAUNCH_CONTRACT: &str = "rustok.core_update_launch";
pub const CORE_RECOVERY_LAUNCH_CONTRACT: &str = "rustok.core_recovery_launch";
pub(crate) const TARGET_TIMEOUT: Duration = Duration::from_secs(5);

/// PostgreSQL catalog/endpoint identity measured by the independent supervisor.
/// No credential or connection URI is accepted in this structure.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreInstallTarget {
    pub system_identifier: String,
    pub database_oid: i64,
    pub database_name: String,
    pub server_address: String,
    pub server_port: i32,
}

impl CoreInstallTarget {
    /// Read the actual connected primary using system catalogs only.
    pub async fn inspect(db: &DatabaseConnection) -> Result<Self, InstallExecutionError> {
        inspect_target(db, false).await
    }
    /// An exact numeric endpoint prevents host selection or redirection via a
    /// connection option. Catalog identity must still be checked after connect.
    pub fn require_endpoint(&self, database_url: &str) -> Result<(), InstallExecutionError> {
        let url = url::Url::parse(database_url)
            .map_err(|_| error("Core preparation requires an explicit PostgreSQL TCP target"))?;
        let host = url
            .host_str()
            .ok_or_else(|| error("Core preparation requires a numeric PostgreSQL endpoint"))?;
        // PostgreSQL is a non-special URL scheme; numeric IPv4 can be parsed
        // as an opaque domain by the URL parser rather than as Host::Ipv4.
        let address = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .map_err(|_| error("Core preparation requires a numeric PostgreSQL endpoint"))?
            .to_string();
        if !matches!(url.scheme(), "postgres" | "postgresql")
            || address != self.server_address
            || i32::from(url.port().unwrap_or(5432)) != self.server_port
            || url.query_pairs().any(|(key, _)| {
                matches!(
                    key.as_ref(),
                    "host" | "hostaddr" | "port" | "dbname" | "service" | "servicefile" | "socket"
                )
            })
        {
            return Err(error(
                "connection URL differs from the independently prepared PostgreSQL endpoint",
            ));
        }
        Ok(())
    }
}

/// Supervisor admission for one exact plan, staged monolith, and retained
/// backup. The independent signer attests that the archive was restore-tested.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreInstallPreparationPayload {
    pub contract: String,
    pub preparation_id: Uuid,
    pub placement: InstancePlacement,
    pub plan_checksum: String,
    pub topology_checksum: String,
    pub target: CoreInstallTarget,
    pub distribution_release_id: Uuid,
    pub artifact_digest: String,
    pub backup_digest: String,
    pub restore_evidence_reference: String,
    pub operations_release_id: Uuid,
    pub signer_key_digest: String,
    pub node_id: Uuid,
    pub actor_id: Uuid,
    pub policy_revision: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreInstallPreparation {
    pub payload: CoreInstallPreparationPayload,
    pub signature: String,
}

impl CoreInstallPreparation {
    /// Verify signed supervisor evidence for the installer and the separately
    /// launched host. The caller supplies the trust anchor out of band and
    /// must separately validate its own placement, role and database.
    pub fn verify_trusted_signature(&self, key: &str) -> Result<String, InstallExecutionError> {
        let payload = &self.payload;
        let (signer_digest, evidence_digest) =
            verify_core_supervisor_evidence(payload, key, &self.signature, "preparation")?;
        let now = Utc::now();
        if payload.contract != CORE_INSTALL_PREPARATION_CONTRACT
            || payload.signer_key_digest != signer_digest
            || payload.preparation_id.is_nil()
            || payload.distribution_release_id.is_nil()
            || payload.node_id.is_nil()
            || payload.actor_id.is_nil()
            || payload.operations_release_id.is_nil()
            || payload.issued_at > now
            || payload.expires_at <= now
            || !valid_reference(&payload.restore_evidence_reference, 256)
            || !valid_reference(&payload.policy_revision, 128)
            || !valid_digest(&payload.artifact_digest)
            || !valid_digest(&payload.backup_digest)
        {
            return Err(error(
                "Core preparation identity, policy, or validity is invalid",
            ));
        }
        Ok(evidence_digest)
    }
}

/// Independent attestation for the exact successor, after the old process
/// has exited and the signed schema/recovery checks have completed. This
/// contract never bootstraps a database or runs migrations.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateLaunchPayload {
    pub contract: String,
    pub launch_plan_digest: String,
    pub drain_evidence_digest: String,
    pub rollout_id: Uuid,
    pub predecessor_rollout_id: Uuid,
    pub distribution_release_id: Uuid,
    pub artifact_digest: String,
    pub node_id: Uuid,
    pub actor_id: Uuid,
    pub policy_revision: String,
    pub placement: InstancePlacement,
    pub target: CoreInstallTarget,
    pub operations_release_id: Uuid,
    pub schema_evidence_digest: String,
    pub recovery_evidence_digest: String,
    pub signer_key_digest: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreUpdateLaunch {
    pub payload: CoreUpdateLaunchPayload,
    pub signature: String,
}

/// Exact values independently resolved by the trusted host/supervisor, not
/// from the document being checked. The target is an observed existing
/// database identity, not just a connection URL.
pub struct CoreUpdateLaunchTrust<'a> {
    pub supervisor_public_key: &'a str,
    pub placement: &'a InstancePlacement,
    pub target: &'a CoreInstallTarget,
    pub operations_release_id: Uuid,
}

impl CoreUpdateLaunch {
    /// Authenticate the distinct successor document before entering its
    /// signed database endpoint. This alone does not bind the owner plan.
    pub fn verify_trusted_signature(&self, key: &str) -> Result<String, InstallExecutionError> {
        self.verify_launch_signature(key, CORE_UPDATE_LAUNCH_CONTRACT)
    }

    pub fn verify_recovery_signature(&self, key: &str) -> Result<String, InstallExecutionError> {
        self.verify_launch_signature(key, CORE_RECOVERY_LAUNCH_CONTRACT)
    }

    fn verify_launch_signature(
        &self,
        key: &str,
        expected_contract: &str,
    ) -> Result<String, InstallExecutionError> {
        let payload = &self.payload;
        let (signer_digest, evidence_digest) =
            verify_core_supervisor_evidence(payload, key, &self.signature, "update launch")?;
        let now = Utc::now();
        if payload.contract != expected_contract
            || payload.signer_key_digest != signer_digest
            || payload.issued_at > now
            || payload.expires_at <= now
            || payload.expires_at - payload.issued_at
                > chrono::Duration::seconds(
                    ModuleStaticNativeLaunchAuthorizationCommand::MAX_LIFETIME_SECONDS,
                )
            || payload.operations_release_id.is_nil()
            || !valid_digest(&payload.schema_evidence_digest)
            || !valid_digest(&payload.recovery_evidence_digest)
            || !valid_digest(&payload.drain_evidence_digest)
            || !valid_digest(&payload.launch_plan_digest)
            || !valid_digest(&payload.artifact_digest)
        {
            return Err(error(
                "Core update launch identity, evidence or validity is invalid",
            ));
        }

        Ok(evidence_digest)
    }

    /// Verify the document and bind its evidence to one Modules plan. The
    /// returned command still needs the owner transaction and operator
    /// authority; it is not a worker lease or a traffic permit.
    pub fn verify_for_launch(
        &self,
        trust: CoreUpdateLaunchTrust<'_>,
        plan: &ModuleStaticNativeLaunchPlan,
        context: ModuleCommandContext,
    ) -> Result<ModuleStaticNativeLaunchAuthorizationCommand, InstallExecutionError> {
        self.verify_for_launch_contract(trust, plan, context, CORE_UPDATE_LAUNCH_CONTRACT)
    }

    pub fn verify_for_recovery_launch(
        &self,
        trust: CoreUpdateLaunchTrust<'_>,
        plan: &ModuleStaticNativeLaunchPlan,
        context: ModuleCommandContext,
    ) -> Result<ModuleStaticNativeLaunchAuthorizationCommand, InstallExecutionError> {
        self.verify_for_launch_contract(trust, plan, context, CORE_RECOVERY_LAUNCH_CONTRACT)
    }

    fn verify_for_launch_contract(
        &self,
        trust: CoreUpdateLaunchTrust<'_>,
        plan: &ModuleStaticNativeLaunchPlan,
        context: ModuleCommandContext,
        expected_contract: &str,
    ) -> Result<ModuleStaticNativeLaunchAuthorizationCommand, InstallExecutionError> {
        let payload = &self.payload;
        let evidence_digest =
            self.verify_launch_signature(trust.supervisor_public_key, expected_contract)?;
        if context.tenant_id.is_some() || context.validate().is_err() {
            return Err(error(
                "Core update launch requires its exact operator context",
            ));
        }

        if payload.rollout_id.is_nil()
            || payload.predecessor_rollout_id.is_nil()
            || payload.distribution_release_id.is_nil()
            || payload.node_id.is_nil()
            || payload.rollout_id == payload.predecessor_rollout_id
            || payload.launch_plan_digest != plan.launch_plan_digest
            || payload.drain_evidence_digest != plan.drain_receipt.evidence_digest
            || payload.rollout_id != plan.candidate.rollout_id
            || payload.rollout_id != plan.drain_receipt.rollout_id
            || payload.predecessor_rollout_id != plan.predecessor.rollout_id
            || payload.predecessor_rollout_id != plan.drain_receipt.predecessor_rollout_id
            || Some(payload.predecessor_rollout_id) != plan.candidate.predecessor_rollout_id
            || payload.distribution_release_id != plan.candidate.distribution_release_id
            || payload.artifact_digest != plan.candidate_artifact_digest
            || payload.node_id.to_string() != plan.node_id
            || plan.drain_receipt.node_id != plan.node_id
            || payload.policy_revision != plan.candidate.policy_revision
            || payload.actor_id != context.actor_id
            || &payload.placement != trust.placement
            || &payload.target != trust.target
            || payload.operations_release_id != trust.operations_release_id
        {
            return Err(error(
                "Core update launch differs from the exact owner plan or target",
            ));
        }
        Ok(ModuleStaticNativeLaunchAuthorizationCommand {
            rollout_id: payload.rollout_id,
            node_id: plan.node_id.clone(),
            expected_launch_plan_digest: payload.launch_plan_digest.clone(),
            signed_evidence_digest: evidence_digest,
            expires_at: payload.expires_at,
            context,
        })
    }
}

pub(crate) fn verify_core_supervisor_evidence(
    payload: &impl Serialize,
    key: &str,
    proof: &str,
    kind: &str,
) -> Result<(String, String), InstallExecutionError> {
    let bytes = rustok_api::manifest_hash::canonical_json_bytes(payload)
        .map_err(|_| error(format!("cannot encode Core {kind} evidence")))?;
    let signing_key: [u8; 32] = STANDARD
        .decode(key)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| error(format!("invalid Core {kind} signer key")))?;
    let signature: [u8; 64] = STANDARD
        .decode(proof)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| error(format!("invalid Core {kind} signature")))?;
    let verifying_key = VerifyingKey::from_bytes(&signing_key)
        .map_err(|_| error(format!("invalid Core {kind} signer key")))?;
    verifying_key
        .verify_strict(&bytes, &Signature::from_bytes(&signature))
        .map_err(|_| error(format!("Core {kind} signature is not trusted")))?;
    Ok((digest(&signing_key), digest(&bytes)))
}

/// Exact files already installed by the trusted host. The installer never
/// writes these files, stages replacements, restores data, or launches a role.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedCoreFiles {
    pub monolith: PathBuf,
    pub recovery_backup: PathBuf,
}

impl InstallerDeployment {
    /// Select the bounded first-install provider without bypassing the signed
    /// tools check or the dedicated live controller mTLS check.
    pub fn prepared_core(
        preparation: CoreInstallPreparation,
        supervisor_public_key: &str,
        files: PreparedCoreFiles,
        tools: InstallerOperationsTools,
        controller: GrpcInstallerController,
        rollout_timeout: Duration,
    ) -> Result<Self, InstallExecutionError> {
        let operations = tools.verify_release(Utc::now())?;
        let provider = PreparedCoreDeployment::new(
            preparation,
            supervisor_public_key,
            files,
            &operations,
            rollout_timeout,
        )?;
        Ok(Self::new(Arc::new(provider), tools, controller))
    }
}

struct PreparedCoreDeployment {
    payload: CoreInstallPreparationPayload,
    evidence_digest: String,
    files: PreparedCoreFiles,
    // Both independently authenticated documents must remain current until
    // the owner has durably accepted the first-install rollout.
    authority_issued_at: DateTime<Utc>,
    authority_expires_at: DateTime<Utc>,
    rollout_timeout: Duration,
    session: Mutex<Option<LeasedCoreSession>>,
}

// The database-local two-int advisory key ('RUST', 'CORE') is disjoint
// from owner-ledger locks. The read-only transaction lives on a dedicated
// connection and gates only the pre-schema first-install attempt.
struct LeasedCoreSession {
    prepared: PreparedCoreSession,
    lease: DatabaseTransaction,
}

#[derive(Clone, PartialEq, Eq)]
struct PreparedCoreSession {
    request: InstallDistributionPreparationRequest,
    evidence: InstallDistributionPreparation,
    binding: InstallDistributionBinding,
    confirmed: bool,
}

impl PreparedCoreDeployment {
    fn new(
        preparation: CoreInstallPreparation,
        key: &str,
        files: PreparedCoreFiles,
        operations: &VerifiedOperationsToolRelease,
        rollout_timeout: Duration,
    ) -> Result<Self, InstallExecutionError> {
        let evidence_digest = preparation.verify_trusted_signature(key)?;
        let payload = preparation.payload;
        let operations = operations.payload();
        if operations.release_id.is_nil()
            || payload.operations_release_id != operations.release_id
            || !files.monolith.is_absolute()
            || !files.recovery_backup.is_absolute()
            || rollout_timeout.is_zero()
            || rollout_timeout > Duration::from_secs(300)
        {
            return Err(error(
                "Core preparation identity, paths, policy, or validity is invalid",
            ));
        }
        let authority_issued_at = payload.issued_at.max(operations.issued_at);
        let authority_expires_at = payload.expires_at.min(operations.expires_at);
        let now = Utc::now();
        if now < authority_issued_at || now >= authority_expires_at {
            return Err(error(
                "Core preparation and operations-tool authority are not current",
            ));
        }
        Ok(Self {
            payload,
            evidence_digest,
            files,
            authority_issued_at,
            authority_expires_at,
            rollout_timeout,
            session: Mutex::new(None),
        })
    }

    fn require_current(&self) -> Result<(), InstallExecutionError> {
        let now = Utc::now();
        if self.authority_issued_at > now || self.authority_expires_at <= now {
            return Err(error(
                "Core preparation or operations-tool authority is not current",
            ));
        }
        Ok(())
    }

    fn prepare_session(
        &self,
        request: &InstallDistributionPreparationRequest,
    ) -> Result<PreparedCoreSession, InstallExecutionError> {
        self.require_current()?;
        request
            .topology
            .validate()
            .map_err(InstallExecutionError::new)?;
        let binding =
            request.topology.distribution.as_ref().ok_or_else(|| {
                error("Core preparation requires the admitted distribution bundle")
            })?;
        binding.validate().map_err(InstallExecutionError::new)?;
        if request.session_id.is_nil()
            || request.create_database
            || request.placement != self.payload.placement
            || request.plan_checksum != self.payload.plan_checksum
            || request.topology.mode != InstallTopologyMode::Monolith
            || request
                .topology
                .roles
                .as_slice()
                .first()
                .map(|role| role.role)
                != Some(InstallRole::Monolith)
            || request.topology.roles.len() != 1
            || installer_checksum(&request.topology)? != self.payload.topology_checksum
            || binding.distribution_release_id != self.payload.distribution_release_id
            || binding.roles.len() != 1
            || binding.roles[0].role != ModuleStaticDistributionRole::Monolith
            || binding.roles[0].artifact_digest != self.payload.artifact_digest
        {
            return Err(error(
                "Core preparation does not authorize this existing database plan or monolith bundle",
            ));
        }
        let evidence = InstallDistributionPreparation {
            request_checksum: request.checksum()?,
            staging_reference: format!(
                "core-staging:{}:{}",
                self.payload.preparation_id, self.payload.artifact_digest
            ),
            recovery_point_reference: format!(
                "core-recovery:{}:{}",
                self.payload.preparation_id, self.evidence_digest
            ),
        };
        Ok(PreparedCoreSession {
            request: request.clone(),
            evidence,
            binding: binding.clone(),
            confirmed: false,
        })
    }

    async fn current_session(&self) -> Result<PreparedCoreSession, InstallExecutionError> {
        let state = self.session.lock().await;
        let leased = state
            .as_ref()
            .ok_or_else(|| error("Core target has not been prepared in this installer process"))?;
        self.check_target(&leased.lease, false).await?;
        Ok(leased.prepared.clone())
    }

    async fn verify_files(&self) -> Result<(), InstallExecutionError> {
        let files = self.files.clone();
        let artifact = self.payload.artifact_digest.clone();
        let backup = self.payload.backup_digest.clone();
        tokio::task::spawn_blocking(move || {
            for (file, expected, label) in [
                (files.monolith, artifact, "staged monolith"),
                (
                    files.recovery_backup,
                    backup,
                    "restore-tested recovery backup",
                ),
            ] {
                if std::fs::symlink_metadata(&file).map_or(true, |metadata| metadata.len() == 0)
                    || rustok_runtime::verify_native_artifact_digest(&file, &expected).is_err()
                {
                    return Err(error(format!(
                        "{label} does not match the signed Core preparation"
                    )));
                }
            }
            Ok(())
        })
        .await
        .map_err(|_| error("Core preparation file verification did not complete"))?
    }

    /// Inspect the canonical, already committed instance layout and the exact
    /// cached bytes consumed by the independent native agent. No layout,
    /// manifest, materialization receipt or rollout is created here.
    async fn inspect_monolith_cache(
        &self,
        session: &PreparedCoreSession,
    ) -> Result<(rustok_runtime::InstanceLayout, u64, bool), InstallExecutionError> {
        self.require_current()?;
        let placement = session.request.placement.clone();
        let source = self.files.monolith.clone();
        let digest = self.payload.artifact_digest.clone();
        let observed = tokio::task::spawn_blocking(move || {
            let root = PathBuf::from(&placement.root);
            if !root.is_absolute() {
                return Err(error(
                    "Core cache requires the absolute signed instance root",
                ));
            }
            let layout = rustok_runtime::inspect_instance_layout(&placement.root, &root)
                .map_err(|_| error("Core cache instance layout is not valid"))?;
            if layout.placement() != &placement
                || !std::fs::symlink_metadata(layout.marker()).is_ok_and(|meta| meta.is_file())
            {
                return Err(error(
                    "Core cache requires the exact prepared instance layout",
                ));
            }
            let metadata = std::fs::symlink_metadata(source)
                .map_err(|_| error("Core staged monolith is unavailable"))?;
            if !metadata.is_file()
                || metadata.len() == 0
                || metadata.len() > rustok_runtime::MAX_DEPLOYMENT_ARTIFACT_BYTES
            {
                return Err(error("Core staged monolith length or type is invalid"));
            }
            let present =
                rustok_runtime::verified_native_cache_entry(&layout, &digest, metadata.len())
                    .map_err(|_| error("Core deployment cache contains an invalid monolith"))?;
            Ok((layout, metadata.len(), present))
        })
        .await
        .map_err(|_| error("Core deployment cache inspection did not complete"))??;
        self.require_current()?;
        Ok(observed)
    }

    /// The shared executor has already committed the signed instance layout.
    /// Copy only verified inert bytes into the existing agent cache; do not
    /// install a role or publish owner evidence. Never replace invalid bytes.
    async fn prepare_monolith_cache(
        &self,
        session: &PreparedCoreSession,
    ) -> Result<(), InstallExecutionError> {
        use tokio::io::AsyncReadExt;
        let (layout, bytes, present) = self.inspect_monolith_cache(session).await?;
        if present {
            return Ok(());
        }
        let remaining = (self.authority_expires_at - Utc::now())
            .to_std()
            .map_err(|_| {
                error("Core preparation or operations-tool authority expired before cache staging")
            })?;
        let transfer = timeout(remaining.min(Duration::from_secs(300)), async {
            let mut source = tokio::fs::File::open(&self.files.monolith)
                .await
                .map_err(|_| error("Core staged monolith could not be opened"))?;
            let metadata = source
                .metadata()
                .await
                .map_err(|_| error("Core staged monolith metadata is unavailable"))?;
            if !metadata.is_file() || metadata.len() != bytes {
                return Err(error("Core staged monolith changed before cache staging"));
            }
            let mut stage = rustok_runtime::NativeArtifactStage::begin(
                &layout,
                &self.payload.artifact_digest,
                bytes,
            )
            .map_err(|_| error("Core deployment cache staging could not begin"))?;
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                self.require_current()?;
                let count = source
                    .read(&mut buffer)
                    .await
                    .map_err(|_| error("Core staged monolith could not be read"))?;
                if count == 0 {
                    break;
                }
                stage
                    .append(&buffer[..count])
                    .await
                    .map_err(|_| error("Core deployment cache staging failed"))?;
            }
            stage
                .finish()
                .await
                .map_err(|_| error("Core deployment cache bytes differ from signed preparation"))
        })
        .await
        .map_err(|_| error("Core deployment cache staging expired or timed out"))??;
        self.require_current()?;
        // An expired/cancelled caller may leave only a verified inert entry;
        // the shared publisher cannot overwrite another file or admit a role.
        let issued_at = self.authority_issued_at;
        let expires_at = self.authority_expires_at;
        tokio::task::spawn_blocking(move || {
            let now = Utc::now();
            if now < issued_at || now >= expires_at {
                return Err(error("Core preparation or operations-tool authority expired before cache publication"));
            }
            transfer
                .publish()
                .map_err(|_| error("Core deployment cache publication was refused"))
        })
        .await
        .map_err(|_| error("Core deployment cache publication did not complete"))??;
        self.require_current()?;
        Ok(())
    }

    /// The signed topology fixes both the admitted monolith digest and linked
    /// composition. Observe the exact staged image in the shared private
    /// process probe before touching the target and again before rollout.
    async fn verify_prepared_monolith(
        &self,
        session: &PreparedCoreSession,
    ) -> Result<(), InstallExecutionError> {
        self.require_current()?;
        let composition = session
            .request
            .topology
            .composition
            .as_ref()
            .ok_or_else(|| error("Core preparation has no signed composition"))?;
        let request = rustok_runtime::RoleMaterializationRequest {
            operation_id: self.payload.preparation_id,
            role: ModuleStaticDistributionRole::Monolith.as_str().to_owned(),
            bundle_digest: session.binding.bundle_root_digest.clone(),
            artifact_digest: self.payload.artifact_digest.clone(),
        };
        verify_staged_core_probe(
            self.files.monolith.clone(),
            request,
            composition,
            self.authority_expires_at,
        )
        .await?;
        self.require_current()
    }

    async fn check_target(
        &self,
        db: &impl ConnectionTrait,
        empty: bool,
    ) -> Result<(), InstallExecutionError> {
        if inspect_target(db, empty).await? != self.payload.target {
            return Err(error(
                "connected PostgreSQL target is not the independently prepared Core database",
            ));
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl InstallDeploymentPort<DatabaseConnection> for PreparedCoreDeployment {
    fn supports_distribution_deployment(&self) -> bool {
        true
    }

    async fn verify_distribution_preparation(
        &self,
        request: &InstallDistributionPreparationRequest,
        database_url: &str,
    ) -> Result<InstallDistributionPreparation, InstallExecutionError> {
        let prepared = self.prepare_session(request)?;
        self.verify_files().await?;
        self.payload.target.require_endpoint(database_url)?;
        self.verify_prepared_monolith(&prepared).await?;
        let mut options = ConnectOptions::new(database_url.to_owned());
        options
            .sqlx_logging(false)
            .connect_timeout(TARGET_TIMEOUT)
            .acquire_timeout(TARGET_TIMEOUT);
        let db = timeout(TARGET_TIMEOUT, Database::connect(options))
            .await
            .map_err(|_| error("Core target verification connection timed out"))?
            .map_err(|_| error("cannot open the independently prepared Core target"))?;
        self.check_target(&db, true).await?;
        self.require_current()?;
        let mut current = self.session.lock().await;
        if let Some(stored) = current.as_ref() {
            if stored.prepared.request != prepared.request {
                return Err(error(
                    "signed Core preparation is already bound to another install session",
                ));
            }
            self.check_target(&stored.lease, true).await?;
            self.require_current()?;
            return Ok(stored.prepared.evidence.clone());
        }
        let lease = timeout(
            TARGET_TIMEOUT,
            db.begin_with_config(
                Some(IsolationLevel::ReadCommitted),
                Some(AccessMode::ReadOnly),
            ),
        )
        .await
        .map_err(|_| error("Core target reservation timed out"))?
        .map_err(|_| error("cannot open the read-only Core target reservation"))?;
        let locked = timeout(
            TARGET_TIMEOUT,
            lease.query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                "SELECT pg_catalog.pg_try_advisory_xact_lock(1381323604, 1129271877) AS reserved",
            )),
        )
        .await
        .map_err(|_| error("Core target reservation timed out"))?
        .map_err(|_| error("cannot reserve the exact Core target"))?
        .ok_or_else(|| error("Core target reservation returned no result"))?
        .try_get::<bool>("", "reserved")
        .map_err(|_| error("Core target reservation returned an invalid result"))?;
        if !locked {
            return Err(error(
                "another installer already holds the Core target reservation",
            ));
        }
        self.check_target(&lease, true).await?;
        self.require_current()?;
        *current = Some(LeasedCoreSession {
            prepared: prepared.clone(),
            lease,
        });
        Ok(prepared.evidence)
    }

    async fn confirm_distribution_target(
        &self,
        db: &DatabaseConnection,
        request: &InstallDistributionPreparationRequest,
        evidence: &InstallDistributionPreparation,
    ) -> Result<(), InstallExecutionError> {
        self.require_current()?;
        let prepared = self.current_session().await?;
        if &prepared.request != request || &prepared.evidence != evidence {
            return Err(error(
                "Core preparation evidence belongs to another installer attempt",
            ));
        }
        // The earlier probe used a private exact image. Refuse changed
        // staged bytes or recovery evidence before the first owner write.
        self.verify_files().await?;
        self.require_current()?;
        self.check_target(db, true).await?;
        let mut state = self.session.lock().await;
        let current = state
            .as_mut()
            .filter(|x| &x.prepared.request == request && &x.prepared.evidence == evidence)
            .ok_or_else(|| error("Core preparation session changed before migration"))?;
        self.check_target(&current.lease, true).await?;
        self.require_current()?;
        // A valid private probe is not proof that the independent agent can
        // read the selected bytes. Stage only after the exact target and layout
        // are confirmed; recheck the reservation immediately after the copy.
        self.prepare_monolith_cache(&prepared).await?;
        // Copying a large executable may take time; do not let it extend the
        // earlier file verification or make an archive changed meanwhile valid.
        self.verify_files().await?;
        let (_, _, present) = self.inspect_monolith_cache(&prepared).await?;
        if !present {
            return Err(error(
                "Core deployment cache monolith is missing before migration",
            ));
        }
        self.check_target(db, true).await?;
        self.check_target(&current.lease, true).await?;
        self.require_current()?;
        current.prepared.confirmed = true;
        Ok(())
    }

    async fn deploy_distribution(
        &self,
        db: &DatabaseConnection,
        request: InstallDistributionDeploymentRequest,
    ) -> Result<InstallDistributionDeployment, InstallExecutionError> {
        self.require_current()?;
        let session = self.current_session().await?;
        if !session.confirmed
            || request.session_id != session.request.session_id
            || request.preparation != session.evidence
            || request.distribution != session.binding
            || Some(&request.composition) != session.request.topology.composition.as_ref()
            || request.roles.len() != 1
            || request.roles[0].role != InstallRole::Monolith
            || request.roles[0].surfaces.len() != session.request.topology.roles[0].surfaces.len()
            || !session.request.topology.roles[0]
                .surfaces
                .iter()
                .all(|surface| request.roles[0].surfaces.contains(surface))
        {
            return Err(error(
                "rollout no longer matches the Core target confirmed before migration",
            ));
        }
        self.check_target(db, false).await?;
        self.verify_files().await?;
        self.verify_prepared_monolith(&session).await?;
        let (_, _, present) = self.inspect_monolith_cache(&session).await?;
        if !present {
            return Err(error(
                "Core deployment cache monolith is missing before rollout",
            ));
        }
        self.require_current()?;
        let command = bind_install_rollout_command(
            &request,
            ModuleStaticDistributionRolloutRequest {
                distribution_release_id: self.payload.distribution_release_id,
                // Fresh bootstrap imports the signed release at revision one. No
                // updated or replaced head can use this first-install authority.
                expected_release_state_revision: 1,
                expected_distribution_release_revision: 1,
                expected_rollout_state_revision: 0,
                policy_revision: self.payload.policy_revision.clone(),
                installer_preparation_digest: None,
                context: ModuleCommandContext {
                    actor_id: self.payload.actor_id,
                    tenant_id: None,
                    trace_id: format!("core-install:{}", self.payload.preparation_id),
                    correlation_id: request.session_id,
                    idempotency_key: Uuid::nil(),
                },
            },
        )?;
        let owner = ModuleControlPlane::new(db.clone()).static_distribution_rollout(
            PreparedCoreAuthority {
                command: command.clone(),
                issued_at: self.authority_issued_at,
                expires_at: self.authority_expires_at,
            },
            PreparedCoreTopology {
                release_id: self.payload.distribution_release_id,
                artifact_digest: self.payload.artifact_digest.clone(),
                node_id: self.payload.node_id,
                policy_revision: self.payload.policy_revision.clone(),
                preparation_id: self.payload.preparation_id,
            },
        );
        let receipt =
            submit_install_distribution_rollout(&owner, &request, command.clone()).await?;
        let mut last_verified_status = None;
        timeout(self.rollout_timeout, async {
            loop {
                if let Some(observed) =
                    observe_install_distribution_deployment(&owner, &request, command.clone())
                        .await?
                {
                    return Ok(observed);
                }
                let rollout = owner
                    .get(receipt.rollout_id)
                    .await
                    .map_err(|_| error("could not read the authorized Core rollout"))?;
                if matches!(
                    rollout.status,
                    ModuleStaticDistributionRolloutStatus::Failed
                        | ModuleStaticDistributionRolloutStatus::Superseded
                ) {
                    return Err(error("the authorized Core rollout did not converge"));
                }
                last_verified_status = Some(rollout.status);
                sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .map_err(|_| rollout_deadline_error(last_verified_status))?
    }
}

/// One process-only observation under the earlier expiry of the authenticated
/// supervisor preparation and operations-tool release. It is not readiness, a release admission or a second writer.
#[cfg(any(target_os = "linux", windows))]
async fn verify_staged_core_probe(
    artifact: PathBuf,
    request: rustok_runtime::RoleMaterializationRequest,
    composition: &InstallComposition,
    expires_at: DateTime<Utc>,
) -> Result<(), InstallExecutionError> {
    use rustok_runtime::{NativeStartupProbe, snapshot_staged_native_role_for_probe};
    let started = tokio::time::Instant::now();
    let remaining = (expires_at - Utc::now()).to_std().map_err(|_| {
        error("Core preparation or operations-tool authority expired before the native probe")
    })?;
    let deadline = started
        .checked_add(remaining)
        .ok_or_else(|| error("Core preparation native probe deadline is invalid"))?;
    // This only creates a private temporary image; it never creates the
    // installation root, opens its database, or forwards caller credentials.
    let snapshot = tokio::task::spawn_blocking(move || {
        snapshot_staged_native_role_for_probe(&artifact, &request)
    })
    .await
    .map_err(|_| error("Core staged native image verification did not complete"))?
    .map_err(|_| error("Core staged native image differs from signed preparation"))?;
    if tokio::time::Instant::now() >= deadline || Utc::now() >= expires_at {
        return Err(error(
            "Core preparation or operations-tool authority expired before the native probe",
        ));
    }
    let mut probe = NativeStartupProbe::start(snapshot)
        .await
        .map_err(|_| error("Core staged native probe could not start"))?;
    let expired = async {
        loop {
            if Utc::now() >= expires_at {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let observed = tokio::select! {
        biased;
        _ = tokio::time::sleep_until(deadline) => Err(error("Core preparation or operations-tool authority expired during the native probe")),
        _ = expired => Err(error("Core preparation or operations-tool authority expired during the native probe")),
        result = probe.observe() => result.map_err(|_| error("Core staged native probe failed")),
    };
    // Observation can time out or be cancelled at expiry; the same owned
    // child must always be settled before accepting or refusing its result.
    probe
        .settle()
        .await
        .map_err(|_| error("Core native probe termination was not confirmed"))?;
    let response = observed?;
    if tokio::time::Instant::now() >= deadline || Utc::now() >= expires_at {
        return Err(error(
            "Core preparation or operations-tool authority expired during the native probe",
        ));
    }
    if response.composition_revision != composition.revision
        || response.composition_hash != composition.hash
    {
        return Err(error(
            "Core staged native composition differs from signed topology",
        ));
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", windows)))]
async fn verify_staged_core_probe(
    _artifact: PathBuf,
    _request: rustok_runtime::RoleMaterializationRequest,
    _composition: &InstallComposition,
    _expires_at: DateTime<Utc>,
) -> Result<(), InstallExecutionError> {
    Err(error(
        "Core staged native probe is unsupported on this host",
    ))
}

fn rollout_deadline_error(
    status: Option<ModuleStaticDistributionRolloutStatus>,
) -> InstallExecutionError {
    use ModuleStaticDistributionRolloutStatus::{Activating, Degraded, Preparing};

    let message = match status {
        Some(Preparing) => {
            "Modules accepted the Core rollout, but it was still Preparing at the last verified observation before the deadline"
        }
        Some(Activating) => {
            "Modules accepted the Core rollout and recorded readiness, but activation did not converge before the deadline"
        }
        Some(Degraded) => {
            "Modules accepted the Core rollout, but it was Degraded at the last verified observation before the deadline"
        }
        _ => {
            "Modules accepted the Core rollout, but its convergence was not verified before the deadline"
        }
    };
    error(message)
}

#[cfg(test)]
mod rollout_deadline_tests {
    use super::*;

    #[test]
    fn signed_target_rejects_connection_url_redirection() {
        let target = CoreInstallTarget {
            system_identifier: "123".into(),
            database_oid: 456,
            database_name: "core".into(),
            server_address: "127.0.0.1".into(),
            server_port: 5432,
        };
        assert!(
            target
                .require_endpoint("postgres://operator@127.0.0.1/core")
                .is_ok()
        );
        for url in [
            "postgres://operator@localhost/core",
            "postgres://operator@127.0.0.1:5433/core",
            "postgres://operator@127.0.0.1/core?host=other",
            "postgres://operator@127.0.0.1/core?ho%73taddr=127.0.0.2",
            "postgres://operator@127.0.0.1/core?dbname=other",
            "postgres://operator@127.0.0.1/core?service=other",
        ] {
            assert!(target.require_endpoint(url).is_err());
        }
    }

    #[test]
    fn timeout_after_healthy_is_not_described_as_failed_readiness() {
        use ModuleStaticDistributionRolloutStatus::{Activating, Preparing};

        assert!(
            rollout_deadline_error(Some(Activating))
                .to_string()
                .contains("recorded readiness")
        );
        assert!(
            rollout_deadline_error(Some(Preparing))
                .to_string()
                .contains("still Preparing")
        );
        assert!(
            rollout_deadline_error(None)
                .to_string()
                .contains("convergence was not verified")
        );
    }
}

struct PreparedCoreAuthority {
    command: ModuleStaticDistributionRolloutRequest,
    issued_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "signed Core installer authority permits only its exact first-install rollout".into(),
    )
}

/// The owner calls signed installer authority on its transaction, including
/// immediately before commit. Use the database wall clock, not transaction
/// start time or the installer's host clock.
pub(crate) async fn rollout_authority_now(
    tx: &DatabaseTransaction,
) -> Result<DateTime<Utc>, ModuleStaticDistributionRolloutError> {
    let backend = tx.get_database_backend();
    let sql = match backend {
        DatabaseBackend::Postgres => "SELECT clock_timestamp() AS authority_now",
        DatabaseBackend::Sqlite => {
            "SELECT strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now') AS authority_now"
        }
        _ => return Err(denied()),
    };
    let row = tx
        .query_one_raw(Statement::from_string(backend, sql.to_owned()))
        .await
        .map_err(|error| ModuleStaticDistributionRolloutError::Store(error.to_string()))?
        .ok_or_else(denied)?;
    if backend == DatabaseBackend::Sqlite {
        let value: String = row
            .try_get("", "authority_now")
            .map_err(|error| ModuleStaticDistributionRolloutError::Store(error.to_string()))?;
        DateTime::parse_from_rfc3339(&value)
            .map(|time| time.with_timezone(&Utc))
            .map_err(|error| ModuleStaticDistributionRolloutError::Store(error.to_string()))
    } else {
        row.try_get("", "authority_now")
            .map_err(|error| ModuleStaticDistributionRolloutError::Store(error.to_string()))
    }
}

#[async_trait::async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for PreparedCoreAuthority {
    async fn authorize_request(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        command: &ModuleStaticDistributionRolloutRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        let now = rollout_authority_now(transaction).await?;
        if command == &self.command && self.issued_at <= now && now < self.expires_at {
            Ok(())
        } else {
            Err(denied())
        }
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

struct PreparedCoreTopology {
    release_id: Uuid,
    artifact_digest: String,
    node_id: Uuid,
    policy_revision: String,
    preparation_id: Uuid,
}

#[async_trait::async_trait]
impl ModuleStaticDistributionTopologyResolver for PreparedCoreTopology {
    async fn resolve(
        &self,
        release: &ModuleStaticDistributionRelease,
        policy_revision: &str,
    ) -> Result<
        ModuleStaticDistributionTopologySnapshot,
        ModuleStaticDistributionTopologyResolveError,
    > {
        let rejected = || {
            ModuleStaticDistributionTopologyResolveError::Unavailable(
                "Core signed topology does not match the admitted monolith".into(),
            )
        };
        let [role] = release.evidence.roles.as_slice() else {
            return Err(rejected());
        };
        if release.distribution_release_id != self.release_id
            || policy_revision != self.policy_revision
            || role.role != ModuleStaticDistributionRole::Monolith
            || role.artifact_digest != self.artifact_digest
        {
            return Err(rejected());
        }
        let topology_reference = format!("signed-core:{}", self.preparation_id);
        let assignments = vec![ModuleStaticDistributionAssignment {
            node_id: self.node_id.to_string(),
            role: role.role,
            candidate_artifact_digest: role.artifact_digest.clone(),
        }];
        let topology_digest =
            module_static_distribution_topology_digest(&topology_reference, &assignments).map_err(
                |source| ModuleStaticDistributionTopologyResolveError::Store(source.to_string()),
            )?;
        Ok(ModuleStaticDistributionTopologySnapshot {
            topology_reference,
            topology_digest,
            assignments,
        })
    }
}

async fn inspect_target(
    db: &impl ConnectionTrait,
    empty: bool,
) -> Result<CoreInstallTarget, InstallExecutionError> {
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Err(error("Core target preparation requires PostgreSQL"));
    }
    let row = timeout(
        TARGET_TIMEOUT,
        db.query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT c.system_identifier::text AS system_identifier,
                d.oid::bigint AS database_oid, pg_catalog.current_database()::text AS database_name,
                pg_catalog.host(pg_catalog.inet_server_addr()) AS server_address, pg_catalog.inet_server_port() AS server_port
         FROM pg_catalog.pg_control_system() AS c
         JOIN pg_catalog.pg_database AS d ON d.datname = pg_catalog.current_database()
         WHERE NOT pg_catalog.pg_is_in_recovery()
           AND (NOT $1 OR NOT EXISTS (
             SELECT 1 FROM pg_catalog.pg_class AS r JOIN pg_catalog.pg_namespace AS n
                 ON n.oid = r.relnamespace
             WHERE pg_catalog.left(n.nspname, 3) <> 'pg_' AND n.nspname <> 'information_schema'
           ))",
            [empty.into()],
        )),
    )
    .await
    .map_err(|_| error("Core target identity query timed out"))?
    .map_err(|_| {
        error("cannot read the prepared PostgreSQL identity with the configured credentials")
    })?
    .ok_or_else(|| {
        if empty {
            error(
                "Signed first-install apply requires an empty prepared PostgreSQL primary; it cannot update an existing installation",
            )
        } else {
            error("Core target identity requires a prepared PostgreSQL primary")
        }
    })?;
    let invalid = |_| error("Core target identity requires an exact PostgreSQL TCP endpoint");
    Ok(CoreInstallTarget {
        system_identifier: row.try_get("", "system_identifier").map_err(invalid)?,
        database_oid: row.try_get("", "database_oid").map_err(invalid)?,
        database_name: row.try_get("", "database_name").map_err(invalid)?,
        server_address: row.try_get("", "server_address").map_err(invalid)?,
        server_port: row.try_get("", "server_port").map_err(invalid)?,
    })
}

fn installer_checksum(value: &impl Serialize) -> Result<String, InstallExecutionError> {
    rustok_installer::checksum_json(value)
        .map_err(|_| error("cannot checksum Core preparation target"))
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn valid_reference(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

pub(crate) fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}

fn error(message: impl Into<String>) -> InstallExecutionError {
    InstallExecutionError::new(message)
}

#[cfg(test)]
mod core_update_launch_tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use rustok_modules::{
        ModuleStaticDistributionExecutorMode, ModuleStaticDistributionRolloutWorkIdentity,
        ModuleStaticNativePredecessorDrainReceipt,
    };

    fn sign(payload: &CoreUpdateLaunchPayload, key: &SigningKey) -> CoreUpdateLaunch {
        let bytes = rustok_api::manifest_hash::canonical_json_bytes(payload).unwrap();
        CoreUpdateLaunch {
            payload: payload.clone(),
            signature: STANDARD.encode(key.sign(&bytes).to_bytes()),
        }
    }

    #[test]
    fn update_launch_signature_binds_owner_stop_target_artifact_and_operator() {
        let signer = SigningKey::from_bytes(&[42; 32]);
        let trusted = STANDARD.encode(signer.verifying_key().as_bytes());
        let placement = InstancePlacement::new("portable-test-instance");
        let target = CoreInstallTarget {
            system_identifier: "1234".into(),
            database_oid: 456,
            database_name: "test_only".into(),
            server_address: "127.0.0.1".into(),
            server_port: 5544,
        };
        let predecessor = ModuleStaticDistributionRolloutWorkIdentity {
            rollout_id: Uuid::new_v4(),
            predecessor_rollout_id: None,
            rollout_revision: 1,
            status: ModuleStaticDistributionRolloutStatus::Converged,
            distribution_release_id: Uuid::new_v4(),
            distribution_release_revision: 1,
            composition_revision: 1,
            composition_digest: digest(b"old composition"),
            bundle_reference: "cas://old".into(),
            bundle_root_digest: digest(b"old bundle"),
            role_set_digest: digest(b"old roles"),
            policy_revision: "policy:fixture".into(),
            executor_mode: ModuleStaticDistributionExecutorMode::StaticNative,
        };
        let candidate = ModuleStaticDistributionRolloutWorkIdentity {
            rollout_id: Uuid::new_v4(),
            predecessor_rollout_id: Some(predecessor.rollout_id),
            rollout_revision: 2,
            status: ModuleStaticDistributionRolloutStatus::Preparing,
            distribution_release_id: Uuid::new_v4(),
            distribution_release_revision: 2,
            ..predecessor.clone()
        };
        let node_id = Uuid::new_v4();
        let plan = ModuleStaticNativeLaunchPlan {
            launch_plan_digest: digest(b"owner plan"),
            node_id: node_id.to_string(),
            candidate_artifact_digest: digest(b"replacement executable"),
            drain_receipt: ModuleStaticNativePredecessorDrainReceipt {
                rollout_id: candidate.rollout_id,
                predecessor_rollout_id: predecessor.rollout_id,
                node_id: node_id.to_string(),
                idempotency_key: Uuid::new_v4(),
                evidence_digest: digest(b"owner stop receipt"),
            },
            candidate,
            predecessor,
        };
        let context = ModuleCommandContext {
            actor_id: Uuid::new_v4(),
            tenant_id: None,
            trace_id: "update-launch-fixture".into(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        };
        let operations_release_id = Uuid::new_v4();
        let now = Utc::now();
        let payload = CoreUpdateLaunchPayload {
            contract: CORE_UPDATE_LAUNCH_CONTRACT.into(),
            launch_plan_digest: plan.launch_plan_digest.clone(),
            drain_evidence_digest: plan.drain_receipt.evidence_digest.clone(),
            rollout_id: plan.candidate.rollout_id,
            predecessor_rollout_id: plan.predecessor.rollout_id,
            distribution_release_id: plan.candidate.distribution_release_id,
            artifact_digest: plan.candidate_artifact_digest.clone(),
            node_id,
            actor_id: context.actor_id,
            policy_revision: plan.candidate.policy_revision.clone(),
            placement: placement.clone(),
            target: target.clone(),
            operations_release_id,
            schema_evidence_digest: digest(b"migrations and schema"),
            recovery_evidence_digest: digest(b"verified recovery"),
            signer_key_digest: digest(signer.verifying_key().as_bytes()),
            issued_at: now - chrono::Duration::seconds(1),
            expires_at: now + chrono::Duration::seconds(120),
        };
        let trust = || CoreUpdateLaunchTrust {
            supervisor_public_key: &trusted,
            placement: &placement,
            target: &target,
            operations_release_id,
        };
        let approved = sign(&payload, &signer);
        assert_eq!(
            approved
                .verify_for_launch(trust(), &plan, context.clone())
                .unwrap()
                .expected_launch_plan_digest,
            payload.launch_plan_digest,
        );
        let mut wrong_target = target.clone();
        wrong_target.database_oid += 1;
        assert!(
            approved
                .verify_for_launch(
                    CoreUpdateLaunchTrust {
                        target: &wrong_target,
                        ..trust()
                    },
                    &plan,
                    context.clone()
                )
                .is_err()
        );
        assert!(
            approved
                .verify_for_launch(
                    CoreUpdateLaunchTrust {
                        operations_release_id: Uuid::new_v4(),
                        ..trust()
                    },
                    &plan,
                    context.clone()
                )
                .is_err()
        );
        assert!(
            approved
                .verify_for_launch(
                    trust(),
                    &plan,
                    ModuleCommandContext {
                        actor_id: Uuid::new_v4(),
                        ..context.clone()
                    }
                )
                .is_err()
        );

        for invalid in [
            CoreUpdateLaunchPayload {
                artifact_digest: digest(b"different executable"),
                ..payload.clone()
            },
            CoreUpdateLaunchPayload {
                drain_evidence_digest: digest(b"other receipt"),
                ..payload.clone()
            },
            CoreUpdateLaunchPayload {
                contract: CORE_INSTALL_PREPARATION_CONTRACT.into(),
                ..payload.clone()
            },
            CoreUpdateLaunchPayload {
                expires_at: now,
                ..payload.clone()
            },
            CoreUpdateLaunchPayload {
                expires_at: now + chrono::Duration::minutes(30),
                ..payload.clone()
            },
        ] {
            assert!(
                sign(&invalid, &signer)
                    .verify_for_launch(trust(), &plan, context.clone())
                    .is_err()
            );
        }
        let bootstrap = CoreInstallPreparationPayload {
            contract: CORE_INSTALL_PREPARATION_CONTRACT.into(),
            preparation_id: Uuid::new_v4(),
            placement: placement.clone(),
            plan_checksum: digest(b"first-install plan"),
            topology_checksum: digest(b"first-install topology"),
            target: target.clone(),
            distribution_release_id: payload.distribution_release_id,
            artifact_digest: payload.artifact_digest.clone(),
            backup_digest: digest(b"first-install backup"),
            restore_evidence_reference: "fixture:restore".into(),
            operations_release_id,
            signer_key_digest: payload.signer_key_digest.clone(),
            node_id,
            actor_id: context.actor_id,
            policy_revision: payload.policy_revision.clone(),
            issued_at: payload.issued_at,
            expires_at: payload.expires_at,
        };
        let bytes = rustok_api::manifest_hash::canonical_json_bytes(&bootstrap).unwrap();
        let first_install = CoreInstallPreparation {
            payload: bootstrap,
            signature: STANDARD.encode(signer.sign(&bytes).to_bytes()),
        };
        assert!(first_install.verify_trusted_signature(&trusted).is_ok());
        assert!(
            serde_json::from_slice::<CoreUpdateLaunch>(
                &serde_json::to_vec(&first_install).unwrap()
            )
            .is_err()
        );

        let mut tampered = approved;
        tampered.payload.schema_evidence_digest = digest(b"changed without signing");
        assert!(tampered.verify_for_launch(trust(), &plan, context).is_err());
    }
}
