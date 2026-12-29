//! Project the current Modules owner-ledger evidence into an installer receipt.

use std::{collections::HashSet, path::PathBuf, sync::Arc};

use chrono::{DateTime, Utc};

use rustok_artifact_node_transport::GrpcInstallerController;
use rustok_installer::{
    DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE, InstallDeploymentPort,
    InstallDistributionDeployment, InstallDistributionDeploymentRequest,
    InstallDistributionPreparation, InstallDistributionPreparationRequest, InstallExecutionError,
    InstallRoleDeploymentObservation,
};
use rustok_modules::{
    CURRENT_OPERATIONS_TOOL_PROTOCOL, ModuleStaticDistributionInstallBinding,
    ModuleStaticDistributionRolloutAuthorizer, ModuleStaticDistributionRolloutReceipt,
    ModuleStaticDistributionRolloutRequest, ModuleStaticDistributionTopologyResolver,
    OperationsToolProtocolMatrix, OperationsToolRelease, OperationsToolReleasePayload,
    SeaOrmModuleStaticDistributionRolloutService, VerifiedOperationsToolRelease,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

/// Independent operations release and local files chosen by trusted host
/// provisioning, never by an installer request or by a candidate release.
#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallerOperationsTools {
    pub release: OperationsToolRelease,
    pub trusted_signer_public_key: String,
    pub package: PathBuf,
    pub controller: PathBuf,
    pub reconciler: PathBuf,
    pub agent: PathBuf,
}

impl InstallerOperationsTools {
    pub(crate) fn verify_release(
        &self,
        now: DateTime<Utc>,
    ) -> Result<VerifiedOperationsToolRelease, InstallExecutionError> {
        let verified = self
            .release
            .verify(&self.trusted_signer_public_key, now)
            .map_err(|_| {
                InstallExecutionError::new(
                    "installer operations-tool release is not trusted or current",
                )
            })?;
        let release = verified.payload();
        if release.release_id.is_nil()
            || !OperationsToolProtocolMatrix::default()
                .is_compatible(CURRENT_OPERATIONS_TOOL_PROTOCOL, release.protocol_revision)
        {
            return Err(InstallExecutionError::new(
                "installer operations-tool release identity or protocol is incompatible",
            ));
        }
        Ok(verified)
    }

    pub(crate) fn verify(&self, now: DateTime<Utc>) -> Result<(), InstallExecutionError> {
        self.verify_release(now)?;
        let release = &self.release.payload;
        for (component, path, digest) in [
            ("package", &self.package, &release.package_digest),
            ("controller", &self.controller, &release.controller_digest),
            ("reconciler", &self.reconciler, &release.reconciler_digest),
            ("agent", &self.agent, &release.agent_digest),
        ] {
            if !path.is_absolute()
                || rustok_runtime::verify_native_artifact_digest(path, digest).is_err()
            {
                return Err(InstallExecutionError::new(format!(
                    "provisioned installer operations-tool {component} does not match the signed release"
                )));
            }
        }
        Ok(())
    }
}

#[async_trait::async_trait]
trait ControllerIdentityProbe: Send + Sync {
    async fn verify_identity(&self, expected: &OperationsToolReleasePayload) -> Result<(), String>;
}

#[async_trait::async_trait]
impl ControllerIdentityProbe for GrpcInstallerController {
    async fn verify_identity(&self, expected: &OperationsToolReleasePayload) -> Result<(), String> {
        GrpcInstallerController::verify_identity(self, expected).await
    }
}

struct InstallerDeploymentBinding {
    provider: Arc<dyn InstallDeploymentPort<DatabaseConnection>>,
    tools: InstallerOperationsTools,
    controller: Arc<dyn ControllerIdentityProbe>,
}

/// A controller and its independently provisioned tools selected by the host.
/// Without that binding, plan and status remain available but apply is closed.
#[derive(Clone, Default)]
pub struct InstallerDeployment(Option<Arc<InstallerDeploymentBinding>>);

impl InstallerDeployment {
    pub fn new(
        provider: Arc<dyn InstallDeploymentPort<DatabaseConnection>>,
        tools: InstallerOperationsTools,
        controller: GrpcInstallerController,
    ) -> Self {
        Self::with_probe(provider, tools, Arc::new(controller))
    }

    fn with_probe(
        provider: Arc<dyn InstallDeploymentPort<DatabaseConnection>>,
        tools: InstallerOperationsTools,
        controller: Arc<dyn ControllerIdentityProbe>,
    ) -> Self {
        Self(Some(Arc::new(InstallerDeploymentBinding {
            provider,
            tools,
            controller,
        })))
    }

    fn binding(&self) -> Option<&Arc<InstallerDeploymentBinding>> {
        self.0
            .as_ref()
            .filter(|binding| binding.provider.supports_distribution_deployment())
    }

    async fn verified_binding(
        &self,
    ) -> Result<Arc<InstallerDeploymentBinding>, InstallExecutionError> {
        let binding = self.binding().cloned().ok_or_else(|| {
            InstallExecutionError::new(DISTRIBUTION_DEPLOYMENT_UNAVAILABLE_MESSAGE)
        })?;
        let binding = tokio::task::spawn_blocking(move || {
            binding.tools.verify(Utc::now())?;
            if binding.tools.release.payload.expires_at <= Utc::now() {
                return Err(InstallExecutionError::new(
                    "installer operations-tool release expired during verification",
                ));
            }
            Ok(binding)
        })
        .await
        .map_err(|_| {
            InstallExecutionError::new("installer operations-tool verification did not complete")
        })??;
        binding
            .controller
            .verify_identity(&binding.tools.release.payload)
            .await
            .map_err(InstallExecutionError::new)?;
        if binding.tools.release.payload.expires_at <= Utc::now() {
            return Err(InstallExecutionError::new(
                "installer operations-tool release expired during controller authentication",
            ));
        }
        Ok(binding)
    }
}

#[async_trait::async_trait]
impl InstallDeploymentPort<DatabaseConnection> for InstallerDeployment {
    fn supports_distribution_deployment(&self) -> bool {
        self.binding().is_some()
    }

    async fn verify_distribution_preparation(
        &self,
        request: &InstallDistributionPreparationRequest,
        database_url: &str,
    ) -> Result<InstallDistributionPreparation, InstallExecutionError> {
        self.verified_binding()
            .await?
            .provider
            .verify_distribution_preparation(request, database_url)
            .await
    }

    async fn confirm_distribution_target(
        &self,
        runtime: &DatabaseConnection,
        request: &InstallDistributionPreparationRequest,
        preparation: &InstallDistributionPreparation,
    ) -> Result<(), InstallExecutionError> {
        self.verified_binding()
            .await?
            .provider
            .confirm_distribution_target(runtime, request, preparation)
            .await
    }

    async fn deploy_distribution(
        &self,
        runtime: &DatabaseConnection,
        request: InstallDistributionDeploymentRequest,
    ) -> Result<InstallDistributionDeployment, InstallExecutionError> {
        self.verified_binding()
            .await?
            .provider
            .deploy_distribution(runtime, request)
            .await
    }
}

/// Reuse one owner operation per install session. The same session cannot
/// mint another rollout by changing the release or the owner revisions.
pub fn bind_install_rollout_command(
    request: &InstallDistributionDeploymentRequest,
    mut command: ModuleStaticDistributionRolloutRequest,
) -> Result<ModuleStaticDistributionRolloutRequest, InstallExecutionError> {
    if request.session_id.is_nil()
        || command.distribution_release_id != request.distribution.distribution_release_id
        || command.context.tenant_id.is_some()
    {
        return Err(InstallExecutionError::new(
            "installer rollout command does not match the install session and bound release",
        ));
    }
    let preparation_digest = request.preparation.binding_digest()?;
    if command
        .installer_preparation_digest
        .as_ref()
        .is_some_and(|bound| bound != &preparation_digest)
    {
        return Err(InstallExecutionError::new(
            "installer rollout command is bound to different staging or recovery evidence",
        ));
    }
    command.installer_preparation_digest = Some(preparation_digest);
    command.context.correlation_id = request.session_id;
    command.context.idempotency_key =
        Uuid::new_v5(&request.session_id, b"rustok.installer.native-rollout.v1");
    command
        .context
        .validate()
        .map_err(|error| InstallExecutionError::new(error.to_string()))?;
    Ok(command)
}

/// The trusted host supplies its prepared command and authenticated rollout
/// owner. Retry with the original command, including its original CAS fences;
/// never reconstruct those fields with current revisions after a timeout.
pub async fn submit_install_distribution_rollout<A, T>(
    owner: &SeaOrmModuleStaticDistributionRolloutService<A, T>,
    request: &InstallDistributionDeploymentRequest,
    command: ModuleStaticDistributionRolloutRequest,
) -> Result<ModuleStaticDistributionRolloutReceipt, InstallExecutionError>
where
    A: ModuleStaticDistributionRolloutAuthorizer,
    T: ModuleStaticDistributionTopologyResolver,
{
    let command = bind_install_rollout_command(request, command)?;
    let binding = &request.distribution;
    binding.validate().map_err(InstallExecutionError::new)?;
    let expected = ModuleStaticDistributionInstallBinding {
        preparation_id: binding.preparation_id,
        distribution_release_id: binding.distribution_release_id,
        bundle_reference: binding.bundle_reference.clone(),
        bundle_root_digest: binding.bundle_root_digest.clone(),
        role_set_digest: binding.role_set_digest.clone(),
        roles: binding.roles.clone(),
    };
    owner
        .request_install_bound(command, &expected)
        .await
        .map_err(|error| {
            InstallExecutionError::new(format!("cannot submit installer rollout: {error}"))
        })
}

/// Observe the rollout selected by the durable receipt of the original
/// install command. Never accept a rollout ID chosen by a setup client.
pub async fn observe_install_distribution_deployment<A, T>(
    owner: &SeaOrmModuleStaticDistributionRolloutService<A, T>,
    request: &InstallDistributionDeploymentRequest,
    command: ModuleStaticDistributionRolloutRequest,
) -> Result<Option<InstallDistributionDeployment>, InstallExecutionError>
where
    A: ModuleStaticDistributionRolloutAuthorizer,
    T: ModuleStaticDistributionTopologyResolver,
{
    let command = bind_install_rollout_command(request, command)?;
    let binding = &request.distribution;
    binding.validate().map_err(InstallExecutionError::new)?;
    if request.roles.is_empty()
        || request
            .roles
            .iter()
            .map(|role| role.role.static_distribution_role())
            .collect::<HashSet<_>>()
            .len()
            != request.roles.len()
    {
        return Err(InstallExecutionError::new(
            "installer rollout requires exactly one assignment for each requested role",
        ));
    }
    let Some(observed) = owner
        .observe_install_bound(&command)
        .await
        .map_err(|error| {
            InstallExecutionError::new(format!("cannot verify installer rollout: {error}"))
        })?
    else {
        return Ok(None);
    };
    let rollout = observed.rollout();
    let release = observed.release();
    if release.distribution_build_id != binding.preparation_id
        || release.evidence.bundle_reference != binding.bundle_reference
        || release.evidence.bundle_root_digest != binding.bundle_root_digest
        || release.evidence.role_set_digest != binding.role_set_digest
        || release.evidence.roles != binding.roles
        || rollout.assignments.len() != request.roles.len()
    {
        return Err(InstallExecutionError::new(
            "observed distribution does not match the admitted install bundle",
        ));
    }

    let observations = request
        .roles
        .iter()
        .map(|expected| {
            let mut assignments = rollout
                .assignments
                .iter()
                .filter(|assignment| assignment.role == expected.role.static_distribution_role());
            let assignment = assignments
                .next()
                .filter(|_| assignments.next().is_none())
                .ok_or_else(|| {
                    InstallExecutionError::new(
                        "installer rollout must have exactly one observed assignment per role",
                    )
                })?;
            let evidence = assignment.health_evidence.as_ref().ok_or_else(|| {
                InstallExecutionError::new("installer rollout has no role health evidence")
            })?;
            Ok(InstallRoleDeploymentObservation {
                role: expected.role,
                surfaces: expected.surfaces.clone(),
                artifact_digest: assignment.candidate_artifact_digest.clone(),
                health_evidence_reference: evidence.reference.clone(),
            })
        })
        .collect::<Result<Vec<_>, InstallExecutionError>>()?;

    Ok(Some(InstallDistributionDeployment {
        composition: request.composition.clone(),
        distribution: binding.clone(),
        rollout_id: rollout.rollout_id,
        deployment_reference: format!("modules:static-distribution-rollout:{}", rollout.rollout_id),
        observations,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use base64::{Engine, engine::general_purpose::STANDARD};
    use ed25519_dalek::{Signer, SigningKey};
    use rustok_installer::{InstallTopology, InstallTopologyMode, InstancePlacement};
    use rustok_modules::{OPERATIONS_TOOL_RELEASE_CONTRACT, OperationsToolReleasePayload};
    use sha2::{Digest, Sha256};

    fn fixture_release(root: &std::path::Path, protocol_revision: u32) -> InstallerOperationsTools {
        let signing_key = SigningKey::from_bytes(&[61; 32]);
        let public_key = signing_key.verifying_key().to_bytes();
        let digest = |data: &[u8]| format!("sha256:{}", hex::encode(Sha256::digest(data)));
        let write = |name: &str| {
            let path = root.join(name);
            std::fs::write(&path, name).expect("write fixture component");
            (path, digest(name.as_bytes()))
        };
        let (package, package_digest) = write("package");
        let (controller, controller_digest) = write("controller");
        let (reconciler, reconciler_digest) = write("reconciler");
        let (agent, agent_digest) = write("agent");
        let now = Utc::now();
        let payload = OperationsToolReleasePayload {
            contract: OPERATIONS_TOOL_RELEASE_CONTRACT.to_owned(),
            release_id: Uuid::new_v4(),
            version: "test".to_owned(),
            protocol_revision,
            package_digest,
            controller_digest,
            reconciler_digest,
            agent_digest,
            signer_key_digest: digest(&public_key),
            issued_at: now - chrono::Duration::minutes(1),
            expires_at: now + chrono::Duration::hours(1),
        };
        let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload)
            .expect("encode signed operations release");
        InstallerOperationsTools {
            release: OperationsToolRelease {
                payload,
                signature: STANDARD.encode(signing_key.sign(&bytes).to_bytes()),
            },
            trusted_signer_public_key: STANDARD.encode(public_key),
            package,
            controller,
            reconciler,
            agent,
        }
    }

    struct RecordingIdentity(std::sync::atomic::AtomicBool);

    #[async_trait::async_trait]
    impl ControllerIdentityProbe for RecordingIdentity {
        async fn verify_identity(&self, _: &OperationsToolReleasePayload) -> Result<(), String> {
            if self.0.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err("fixture controller identity denied".into())
            }
        }
    }

    struct RecordingController(AtomicUsize);

    #[async_trait::async_trait]
    impl InstallDeploymentPort<DatabaseConnection> for RecordingController {
        fn supports_distribution_deployment(&self) -> bool {
            true
        }

        async fn verify_distribution_preparation(
            &self,
            request: &InstallDistributionPreparationRequest,
            _: &str,
        ) -> Result<InstallDistributionPreparation, InstallExecutionError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(InstallDistributionPreparation {
                request_checksum: request.checksum()?,
                staging_reference: "fixture-staging".into(),
                recovery_point_reference: "fixture-recovery".into(),
            })
        }

        async fn deploy_distribution(
            &self,
            _: &DatabaseConnection,
            _: InstallDistributionDeploymentRequest,
        ) -> Result<InstallDistributionDeployment, InstallExecutionError> {
            Err(InstallExecutionError::new("fixture must not deploy"))
        }
    }

    #[tokio::test]
    async fn never_calls_the_controller_before_verifying_exact_operations_tools() {
        let root = tempfile::tempdir().expect("local fixture");
        let tools = fixture_release(root.path(), CURRENT_OPERATIONS_TOOL_PROTOCOL);
        let controller = Arc::new(RecordingController(AtomicUsize::new(0)));
        let identity = Arc::new(RecordingIdentity(std::sync::atomic::AtomicBool::new(false)));
        let deployment =
            InstallerDeployment::with_probe(controller.clone(), tools.clone(), identity.clone());
        let request = InstallDistributionPreparationRequest {
            session_id: Uuid::new_v4(),
            placement: InstancePlacement::new(root.path().join("instance").display().to_string()),
            topology: InstallTopology::for_mode(InstallTopologyMode::Monolith),
            plan_checksum: "fixture".to_owned(),
            create_database: false,
        };

        for (label, path) in [
            ("package", &tools.package),
            ("controller", &tools.controller),
            ("reconciler", &tools.reconciler),
            ("agent", &tools.agent),
        ] {
            std::fs::write(path, "changed").expect("alter test file");
            let err = deployment
                .verify_distribution_preparation(&request, "not a connection")
                .await
                .expect_err("changed tools must be rejected");
            assert!(err.to_string().contains(label));
            assert_eq!(controller.0.load(Ordering::SeqCst), 0);
            std::fs::write(path, label).expect("restore test file");
        }

        let err = deployment
            .verify_distribution_preparation(&request, "not a connection")
            .await
            .expect_err("a local match without a live identity must fail");
        assert!(
            err.to_string()
                .contains("fixture controller identity denied")
        );
        assert_eq!(controller.0.load(Ordering::SeqCst), 0);
        identity.0.store(true, Ordering::SeqCst);

        let proof = deployment
            .verify_distribution_preparation(&request, "not a connection")
            .await
            .expect("matching tools can request preparation");
        assert_eq!(proof.request_checksum, request.checksum().unwrap());
        assert_eq!(controller.0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn rejects_signed_but_incompatible_or_expired_tools_and_wrong_signer() {
        let root = tempfile::tempdir().expect("local fixture");
        let wrong_protocol = fixture_release(root.path(), CURRENT_OPERATIONS_TOOL_PROTOCOL + 1);
        let err = wrong_protocol
            .verify(Utc::now())
            .expect_err("wrong protocol");
        assert!(err.to_string().contains("protocol"));

        let mut tools = fixture_release(root.path(), CURRENT_OPERATIONS_TOOL_PROTOCOL);
        let err = tools
            .verify(tools.release.payload.expires_at)
            .expect_err("expired release");
        assert!(err.to_string().contains("not trusted or current"));

        tools.trusted_signer_public_key = STANDARD.encode([9; 32]);
        let err = tools.verify(Utc::now()).expect_err("wrong signer");
        assert!(err.to_string().contains("not trusted or current"));
    }
}
