//! Mounted consumer of the actual catalog produced by the publication fixtures.
//! The test host contributes only tenant/actor authority and exact deployment
//! policy. The owner, private pull worker, verifier, durable CAS, RBAC owner,
//! local capability-free sandbox readiness and transition receipts are real.

use rustok_modules::{
    ArtifactAdmissionCommand, ArtifactAdmissionReceiptRequest, ArtifactBlobStore,
    ArtifactOperatorAuthorizer, ArtifactPermissionRegistrationStatus, ArtifactRuntime,
    ArtifactRuntimeReadinessProbe, ArtifactServingAuthorization, ArtifactServingPolicy,
    ArtifactVerificationEvidence, ExecutorPoolRegistration, GovernedArtifactTransitionCommand,
    GovernedArtifactTransitionError, InstalledModuleArtifact, ModuleControlPlane,
    ModuleInstallationError, ModuleInstallationScope, ModuleTransitionFinalizeCommand,
    ModuleTransitionState, OciArtifactReference, OwnerPlacementPolicy, RuntimeFingerprint,
    TransitionRollbackRequest, TrustPolicyRevision,
};
use rustok_rbac::RbacArtifactPermissionCatalog;
use rustok_sandbox::{SandboxExecutorPlacement, SandboxPolicy, SandboxRuntime};
use rustok_storage::{StorageConfig, StorageRuntime};
use rustok_verification_transport::{GrpcArtifactRegistry, GrpcTrustVerifier};
use rustok_worker_transport::MutualTlsClientConfig;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, Statement};
use std::{path::Path, sync::Arc, time::Duration};
use tonic::transport::Endpoint;
use uuid::Uuid;

use super::{context, count, digest};

#[derive(Clone)]
struct FixtureAuthority {
    tenant: Uuid,
    actor: Uuid,
}

impl FixtureAuthority {
    fn check(
        &self,
        scope: &ModuleInstallationScope,
        context: &rustok_modules::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        if *scope
            == (ModuleInstallationScope::Tenant {
                tenant_id: self.tenant,
            })
            && context.tenant_id == Some(self.tenant)
            && context.actor_id == self.actor
        {
            Ok(())
        } else {
            Err(ModuleInstallationError::OperatorAuthorizationDenied)
        }
    }
}

#[async_trait::async_trait]
impl ArtifactOperatorAuthorizer for FixtureAuthority {
    async fn authorize_identity(
        &self,
        _: &DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &rustok_modules::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        self.check(scope, context)
    }
    async fn authorize_operator(
        &self,
        _: &DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &rustok_modules::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        self.check(scope, context)
    }
    async fn ensure_authority_at_commit(
        &self,
        _: &DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &rustok_modules::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        self.check(scope, context)
    }
}

// Test-host policy with a deliberate deny switch. No trust/verifier decision
// or permission registration is manufactured by this adapter.
struct FixturePolicy {
    tenant: Uuid,
    approved: Vec<(OciArtifactReference, String)>,
    deny: Option<OciArtifactReference>,
}

impl ArtifactServingPolicy for FixturePolicy {
    fn authorize_selection(
        &self,
        artifact: &InstalledModuleArtifact,
        evidence: &ArtifactVerificationEvidence,
        policy: &SandboxPolicy,
    ) -> Result<(), ModuleInstallationError> {
        if artifact.scope
            != (ModuleInstallationScope::Tenant {
                tenant_id: self.tenant,
            })
            || self.deny.as_ref() == Some(&artifact.reference)
            || !self.approved.iter().any(|(reference, descriptor_digest)| {
                reference == &artifact.reference
                    && descriptor_digest
                        == &rustok_modules::canonical_artifact_descriptor_digest(
                            &artifact.descriptor,
                        )
            })
            || evidence.manifest_digest != artifact.reference.digest
            || evidence.payload_digest != artifact.descriptor.artifact_digest
            || evidence.trust_policy_revision != 3
            || evidence.capability_policy_revision != 5
            || artifact.capability_grant_revision != 7
            || !evidence.signature_verified
            || !evidence.provenance_verified
            || !evidence.sbom_verified
            || !evidence.license_policy_verified
            || !evidence.vulnerability_policy_verified
            || !policy.grants.is_empty()
        {
            return Err(ModuleInstallationError::ServingPolicyDenied);
        }
        Ok(())
    }
}

fn tls(root: &Path, identity: &str) -> MutualTlsClientConfig {
    MutualTlsClientConfig::new(
        std::fs::read(root.join(format!("{identity}.pem"))).unwrap(),
        std::fs::read(root.join(format!("{identity}.key"))).unwrap(),
        std::fs::read(root.join("ca.pem")).unwrap(),
        "localhost",
    )
    .unwrap()
}

fn pull_calls(root: &Path) -> usize {
    std::fs::read_to_string(root.join("pull.calls")).map_or(0, |s| s.lines().count())
}

async fn expect_active(db: &DatabaseConnection, tenant: Uuid, expected: Uuid) {
    let rows = db.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT i.installation_id FROM module_artifact_installations i JOIN module_artifact_admissions a ON a.installation_id=i.installation_id WHERE i.tenant_id=$1 AND a.status='active'",
        vec![tenant.into()],
    )).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].try_get::<Uuid>("", "installation_id").unwrap(),
        expected
    );
}

pub(super) struct FixtureRuntime {
    pub pool_id: &'static str,
    pub runtime_abi: &'static str,
    pub sandbox: SandboxRuntime,
    pub capability_routes: Vec<String>,
}

pub(super) async fn verify(
    root: &Path,
    db: &DatabaseConnection,
    slug: &str,
    registry_id: &str,
    releases: &[(&str, &OciArtifactReference)],
    fixture: FixtureRuntime,
) {
    let owner = ModuleControlPlane::new(db.clone());
    let initial_pulls = pull_calls(root);
    assert!((1..=2).contains(&releases.len()));
    if releases.len() == 2 {
        assert_ne!(releases[0].1.digest, releases[1].1.digest);
    }
    let release_count = i64::try_from(releases.len()).unwrap();
    // The test host supplies an active native-composition snapshot rather than
    // replacing the owner's existing reserved-native check.
    owner
        .composition()
        .ensure_active_snapshot(
            &serde_json::json!({"modules":{"native_reserved":{}}}),
            "published-lifecycle-fixture",
        )
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
        "INSERT INTO tenants (id,name,slug,settings,default_locale,is_active,created_at,updated_at) VALUES ($1,'Lifecycle fixture',$2,'{}','en',TRUE,CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)",
        vec![tenant.into(), format!("fixture-{}", tenant.simple()).into()],
    )).await.unwrap();
    let scope = ModuleInstallationScope::Tenant { tenant_id: tenant };
    let authority = Arc::new(FixtureAuthority { tenant, actor });
    let trust = TrustPolicyRevision {
        trust_policy_revision: 3,
        capability_policy_revision: 5,
        capability_grant_revision: 7,
    };

    let registry = GrpcArtifactRegistry::connect_with_tls(
        Endpoint::from_shared(std::env::var("RUSTOK_OWNER_LIFECYCLE_PULL_ENDPOINT").unwrap())
            .unwrap(),
        tls(root, "denied").tls_config(),
    )
    .await
    .unwrap();
    let verifier = Arc::new(
        GrpcTrustVerifier::connect_with_tls(
            Endpoint::from_shared(
                std::env::var("RUSTOK_REGISTRY_VALIDATION_VERIFICATION_ENDPOINT").unwrap(),
            )
            .unwrap(),
            tls(root, "allowed").tls_config(),
        )
        .await
        .unwrap(),
    );
    let mut storage_config = StorageConfig::default();
    storage_config.bind_local_base_dir(root.join("lifecycle-cas"));
    storage_config.local.fsync = true;
    let storage = StorageRuntime::from_config(&storage_config).await.unwrap();
    let blobs = owner.artifact_blob_store(storage);
    let registrar = RbacArtifactPermissionCatalog::new(db.clone());
    let installer = owner.authorized_artifact_installer(
        registry,
        blobs.clone(),
        verifier,
        trust,
        registrar.clone(),
        authority.clone(),
    );

    let contracts = owner
        .publication()
        .published_artifact_contracts()
        .await
        .unwrap();
    let approved = contracts
        .iter()
        .map(|contract| {
            let (_, reference) = releases
                .iter()
                .find(|(version, reference)| {
                    contract.descriptor.version == *version
                        && contract.artifact.oci_manifest_digest == reference.digest
                })
                .copied()
                .unwrap();
            assert_eq!(contract.descriptor.slug, slug);
            assert_eq!(contract.artifact.repository, reference.repository);
            (
                reference.clone(),
                rustok_modules::canonical_artifact_descriptor_digest(&contract.descriptor),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(approved.len(), releases.len());
    let serving_authority = |deny| ArtifactServingAuthorization {
        operator: authority.clone(),
        policy: Some(Arc::new(FixturePolicy {
            tenant,
            approved: approved.clone(),
            deny,
        })),
    };
    let transitions = owner.authorized_artifact_transitions(serving_authority(None));

    // Register the actual local sandbox executor identity. It cannot mint an
    // isolated-worker receipt, and all smoke calls have zero capabilities.
    let binary_digest = digest(&std::fs::read(std::env::current_exe().unwrap()).unwrap());
    let pool = owner
        .executor_pool_registry()
        .register_or_resume(&ExecutorPoolRegistration {
            pool_id: fixture.pool_id.into(),
            fingerprint: RuntimeFingerprint {
                executor_binary_digest: binary_digest.clone(),
                engine_build_digest: binary_digest,
                engine_config_revision: "fixture-capability-free".into(),
                isolated_worker_image_digest: None,
                target_cpu_contract: std::env::consts::ARCH.into(),
                runtime_abi: fixture.runtime_abi.into(),
            },
            placement: SandboxExecutorPlacement::InProcess,
            placement_attestation: None,
        })
        .await
        .unwrap();
    let runtime = ArtifactRuntime::new(blobs.clone(), fixture.sandbox);
    let probe =
        ArtifactRuntimeReadinessProbe::new(runtime, pool.clone(), fixture.capability_routes)
            .unwrap();
    let readiness = [owner.executor_readiness(Arc::new(blobs.clone()), Arc::new(probe))];

    let mut installed = Vec::new();
    let mut activated = Vec::new();
    for &(version, reference) in releases {
        let review = owner
            .review_published_artifact_dependencies(slug, version, scope.clone(), 1, trust)
            .await
            .unwrap();
        assert_eq!(&review.reference, reference);
        assert_eq!(review.registry_id, registry_id);
        let payload_digest = review.descriptor.artifact_digest.clone();
        let command = ArtifactAdmissionCommand {
            reference: review.reference,
            scope: scope.clone(),
            dependency_lock: review.dependency_review.dependency_lock,
            platform_version: env!("CARGO_PKG_VERSION").into(),
            dependency_review_digest: Some(review.dependency_review.review_digest),
            sandbox_policy: SandboxPolicy::default(),
            context: context(actor, Some(tenant)),
        };
        command
            .validate_policy_for_descriptor(&review.descriptor)
            .unwrap();
        let receipt_request = ArtifactAdmissionReceiptRequest {
            scope: scope.clone(),
            context: command.context.clone(),
            slug: slug.into(),
            version: version.into(),
            request_digest: command.request_digest().unwrap(),
        };
        let pulls_before = pull_calls(root);
        let admission = installer.admit(command).await.unwrap();
        assert!(admission.created);
        assert_eq!(
            admission.permission_registration,
            ArtifactPermissionRegistrationStatus::Registered
        );
        assert_eq!(pull_calls(root), pulls_before + 1);
        assert_eq!(
            digest(&blobs.get_verified(&payload_digest).await.unwrap()),
            payload_digest
        );
        let replay = owner
            .replay_published_artifact_admission(
                receipt_request.clone(),
                registrar.clone(),
                authority.clone(),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(replay.installation_id, admission.installation_id);
        let mut foreign = receipt_request;
        foreign.context.actor_id = Uuid::new_v4();
        assert!(
            owner
                .replay_published_artifact_admission(foreign, registrar.clone(), authority.clone())
                .await
                .is_err()
        );
        assert_eq!(pull_calls(root), pulls_before + 1);
        let inventory = owner
            .authorized_artifact_serving(serving_authority(None))
            .tenant_artifact_inventory(tenant, &context(actor, Some(tenant)))
            .await
            .unwrap();
        assert!(
            inventory
                .iter()
                .any(|entry| entry.installation_id == admission.installation_id
                    && entry.status == "admitted"
                    && entry.revision == "1")
        );
        if let Some(previous) = installed.last() {
            expect_active(db, tenant, *previous).await;
        } else {
            assert_eq!(
                inventory
                    .iter()
                    .filter(|entry| entry.status == "active")
                    .count(),
                0
            );
        }
        let command = GovernedArtifactTransitionCommand {
            candidate_installation_id: admission.installation_id,
            scope: scope.clone(),
            expected_candidate_revision: 1,
            context: context(actor, Some(tenant)),
            reason: format!("fixture activation {version}"),
            actor_can_manage_modules: true,
            placement_policy: OwnerPlacementPolicy {
                policy_revision: 1,
                required_placement: SandboxExecutorPlacement::InProcess,
                allow_in_process_fallback: false,
            },
            required_pools: vec![pool.clone()],
            observation_duration: Duration::from_secs(120),
        };
        let denied = owner
            .authorized_artifact_transitions(serving_authority(Some(reference.clone())))
            .start_governed_automatic_artifact_transition(command.clone(), &readiness)
            .await;
        assert!(matches!(denied,
            Err(GovernedArtifactTransitionError::Conflict(ref reason))
                if reason == "current deployment serving approval is missing or stale"
        ));
        if let Some(previous) = installed.last() {
            expect_active(db, tenant, *previous).await;
        } else {
            assert_eq!(count(db, "SELECT count(*) AS count FROM module_artifact_installations i JOIN module_artifact_admissions a ON a.installation_id=i.installation_id WHERE i.tenant_id=$1 AND a.status='active'", vec![tenant.into()]).await, 0);
        }
        let transition = transitions
            .start_governed_automatic_artifact_transition(command.clone(), &readiness)
            .await
            .unwrap();
        assert!(matches!(
            transition.checkpoint.state,
            ModuleTransitionState::Observing { .. }
        ));
        assert_eq!(
            transition.activation.predecessor_installation_id,
            installed.last().copied()
        );
        assert_eq!(transition.readiness_receipt_ids.len(), installed.len() + 1);
        expect_active(db, tenant, admission.installation_id).await;
        let receipts = db.query_all_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT installation_id, smoke_output_digest FROM module_executor_readiness_receipts WHERE operation_id=$1",
            vec![transition.checkpoint.operation_id.into()],
        )).await.unwrap();
        assert_eq!(receipts.len(), installed.len() + 1);
        let current = receipts
            .iter()
            .find(|row| {
                row.try_get::<Uuid>("", "installation_id").unwrap() == admission.installation_id
            })
            .unwrap();
        assert_eq!(
            current
                .try_get::<String>("", "smoke_output_digest")
                .unwrap(),
            digest(&serde_json::to_vec(&serde_json::json!({"version":version})).unwrap())
        );
        if let Some(previous) = installed.last() {
            let retained = receipts
                .iter()
                .find(|row| row.try_get::<Uuid>("", "installation_id").unwrap() == *previous)
                .unwrap();
            assert_eq!(
                retained
                    .try_get::<String>("", "smoke_output_digest")
                    .unwrap(),
                digest(&serde_json::to_vec(&serde_json::json!({"version":releases[0].0})).unwrap())
            );
        }
        let replay = transitions
            .start_governed_automatic_artifact_transition(command, &readiness)
            .await
            .unwrap();
        assert!(replay.resumed);
        assert_eq!(replay.activation, transition.activation);
        assert_eq!(pull_calls(root), pulls_before + 1);
        if installed.is_empty() {
            // Explicitly attest and close the first observation before
            // preparing the successor. Elapsed time is not treated as health.
            let converged = transitions
                .finalize(ModuleTransitionFinalizeCommand {
                    operation_id: transition.checkpoint.operation_id,
                    expected_revision: transition.checkpoint.revision,
                    context: context(actor, Some(tenant)),
                    actor_can_manage_modules: true,
                })
                .await
                .unwrap();
            assert!(matches!(
                converged.checkpoint.state,
                ModuleTransitionState::Converged { .. }
            ));
            expect_active(db, tenant, admission.installation_id).await;
        }
        installed.push(admission.installation_id);
        activated.push(transition);
    }

    if releases.len() == 2 {
        let successor = &activated[1];
        let rollback = TransitionRollbackRequest {
            operation_id: successor.checkpoint.operation_id,
            expected_checkpoint_revision: Some(successor.checkpoint.revision),
            scope: scope.clone(),
            context: context(actor, Some(tenant)),
            reason: "fixture restore exact retained predecessor".into(),
        };
        assert!(
            owner
                .authorized_artifact_serving(serving_authority(Some(releases[0].1.clone())))
                .rollback_transition_operation(rollback.clone())
                .await
                .is_err()
        );
        expect_active(db, tenant, installed[1]).await;
        let store = owner.authorized_artifact_serving(serving_authority(None));
        let restored = store
            .rollback_transition_operation(rollback.clone())
            .await
            .unwrap();
        assert_eq!(restored.target_installation_id, installed[0]);
        assert_eq!(
            store.rollback_transition_operation(rollback).await.unwrap(),
            restored
        );
        expect_active(db, tenant, installed[0]).await;
        let checkpoint = transitions
            .checkpoint(successor.checkpoint.operation_id, Some(tenant))
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            checkpoint.state,
            ModuleTransitionState::RecoveredToPredecessor { .. }
        ));
    }
    assert_eq!(
        pull_calls(root),
        initial_pulls + releases.len(),
        "activation and rollback cannot contact the registry"
    );
    assert_eq!(
        count(
            db,
            "SELECT count(*) AS count FROM module_artifact_admissions",
            vec![]
        )
        .await,
        release_count
    );
    assert_eq!(
        count(
            db,
            "SELECT count(*) AS count FROM module_artifact_admission_commands",
            vec![]
        )
        .await,
        release_count
    );
    assert_eq!(
        count(
            db,
            "SELECT count(*) AS count FROM rbac_artifact_permission_installations",
            vec![]
        )
        .await,
        release_count
    );
    assert_eq!(count(db, "SELECT count(*) AS count FROM sys_events WHERE tenant_id=$1 AND event_type='module.artifact.admitted'", vec![tenant.into()]).await, release_count);
    assert_eq!(count(db, "SELECT count(*) AS count FROM sys_events WHERE tenant_id=$1 AND event_type='module.artifact.rolled_back'", vec![tenant.into()]).await, release_count - 1);
    assert_eq!(
        owner
            .publication()
            .published_artifact_contracts()
            .await
            .unwrap()
            .len(),
        releases.len()
    );
    assert_eq!(count(db, "SELECT count(*) AS count FROM sys_events WHERE tenant_id=$1 AND event_type='module.artifact.activated'", vec![tenant.into()]).await, release_count);
}
