//! Existing-target Core bootstrap backed by independently signed recovery evidence.

use std::{path::PathBuf, sync::Arc, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use ed25519_dalek::{Signature, VerifyingKey};
use rustok_artifact_node_transport::GrpcInstallerController;
use rustok_installer::{
    InstallDeploymentPort, InstallDistributionBinding, InstallDistributionDeployment,
    InstallDistributionDeploymentRequest, InstallDistributionPreparation,
    InstallDistributionPreparationRequest, InstallExecutionError, InstallRole, InstallTopologyMode,
    InstancePlacement,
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
    module_static_distribution_topology_digest,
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
const TARGET_TIMEOUT: Duration = Duration::from_secs(5);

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
        let bytes = rustok_api::manifest_hash::canonical_json_bytes(payload)
            .map_err(|_| error("cannot encode Core preparation evidence"))?;
        let signing_key: [u8; 32] = STANDARD
            .decode(key)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| error("invalid Core preparation signer key"))?;
        let signature: [u8; 64] = STANDARD
            .decode(&self.signature)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| error("invalid Core preparation signature"))?;
        let verifying_key = VerifyingKey::from_bytes(&signing_key)
            .map_err(|_| error("invalid Core preparation signer key"))?;
        verifying_key
            .verify_strict(&bytes, &Signature::from_bytes(&signature))
            .map_err(|_| error("Core preparation signature is not trusted"))?;
        let now = Utc::now();
        if payload.contract != CORE_INSTALL_PREPARATION_CONTRACT
            || payload.signer_key_digest != digest(&signing_key)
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
        Ok(digest(&bytes))
    }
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
        let provider = PreparedCoreDeployment::new(
            preparation,
            supervisor_public_key,
            files,
            tools.release.payload.release_id,
            rollout_timeout,
        )?;
        Ok(Self::new(Arc::new(provider), tools, controller))
    }
}

struct PreparedCoreDeployment {
    payload: CoreInstallPreparationPayload,
    evidence_digest: String,
    files: PreparedCoreFiles,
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
        operations_release_id: Uuid,
        rollout_timeout: Duration,
    ) -> Result<Self, InstallExecutionError> {
        let evidence_digest = preparation.verify_trusted_signature(key)?;
        let payload = preparation.payload;
        if operations_release_id.is_nil()
            || payload.operations_release_id != operations_release_id
            || !files.monolith.is_absolute()
            || !files.recovery_backup.is_absolute()
            || rollout_timeout.is_zero()
            || rollout_timeout > Duration::from_secs(300)
        {
            return Err(error(
                "Core preparation identity, paths, policy, or validity is invalid",
            ));
        }
        Ok(Self {
            payload,
            evidence_digest,
            files,
            rollout_timeout,
            session: Mutex::new(None),
        })
    }

    fn require_current(&self) -> Result<(), InstallExecutionError> {
        let now = Utc::now();
        if self.payload.issued_at > now || self.payload.expires_at <= now {
            return Err(error("Core preparation evidence is not current"));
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
        self.check_target(db, true).await?;
        let mut state = self.session.lock().await;
        let current = state
            .as_mut()
            .filter(|x| &x.prepared.request == request && &x.prepared.evidence == evidence)
            .ok_or_else(|| error("Core preparation session changed before migration"))?;
        self.check_target(&current.lease, true).await?;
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
                expires_at: self.payload.expires_at,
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
    expires_at: DateTime<Utc>,
}

fn denied() -> ModuleStaticDistributionRolloutError {
    ModuleStaticDistributionRolloutError::AuthorizationDenied(
        "signed Core installer authority permits only its exact first-install rollout".into(),
    )
}

#[async_trait::async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for PreparedCoreAuthority {
    async fn authorize_request(
        &self,
        command: &ModuleStaticDistributionRolloutRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        if command == &self.command && Utc::now() < self.expires_at {
            Ok(())
        } else {
            Err(denied())
        }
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
        error("Core install requires an empty prepared primary database before migration")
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

fn valid_digest(value: &str) -> bool {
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
