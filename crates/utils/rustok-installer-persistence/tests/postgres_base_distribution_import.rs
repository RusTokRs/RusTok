use std::{error::Error, io::Write};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{Duration, Utc};
use ed25519_dalek::{Signer, SigningKey};
use rustok_installer::{
    AdminBootstrap, InstallBootstrapPort, InstallComposition, InstallDistributionBinding,
    InstallDistributionPreparation, InstallDistributionPreparationRequest, InstallPlan,
    InstallSchemaPort, InstancePlacement, SecretValue, TenantBootstrap,
    distribution_deployment_request, load_base_distribution_receipt,
};
use rustok_installer_persistence::{
    SeaOrmInstallerPorts, observe_install_distribution_deployment,
    submit_install_distribution_rollout,
};
use rustok_migrations::{Migrator, verification::validate_journal};
use rustok_modules::{
    MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT, ModuleCommandContext,
    ModuleStaticDistributionBootstrapPreparation, ModuleStaticDistributionBootstrapReceipt,
    ModuleStaticDistributionBootstrapReceiptPayload, ModuleStaticDistributionBuildEvidence,
    ModuleStaticDistributionExecutorMode, ModuleStaticDistributionItem,
    ModuleStaticDistributionReleaseAdmission, ModuleStaticDistributionRole,
    ModuleStaticDistributionRoleArtifact, ModuleStaticDistributionRolloutRequest,
    module_static_distribution_composition_digest, resolve_static_distribution_install_binding,
};
use rustok_modules::{
    ModuleControlPlane, ModuleReconciliationEvidence, ModuleReconciliationPhase,
    ModuleStaticDistributionAgentPort, ModuleStaticDistributionAssignment,
    ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRelease,
    ModuleStaticDistributionRolloutAuthorizer, ModuleStaticDistributionRolloutError,
    ModuleStaticDistributionRolloutReceipt, ModuleStaticDistributionRolloutStatus,
    ModuleStaticDistributionTopologyResolveError, ModuleStaticDistributionTopologyResolver,
    ModuleStaticDistributionTopologySnapshot, module_static_distribution_topology_digest,
};
use rustok_test_utils::db::{
    assert_postgres_table_missing, connect_postgres, create_postgres_database,
    drop_postgres_database_if_exists, postgres_database_url, unique_postgres_database_name,
};
use sea_orm_migration::MigratorTrait;
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[cfg(target_os = "linux")]
#[path = "support/native_handoff.rs"]
mod native_handoff;

#[tokio::test]
#[ignore = "requires isolated PostgreSQL and RUSTOK_MIGRATION_SMOKE_ADMIN_URL"]
async fn postgres_signed_base_distribution_survives_install_schema() -> Result<(), Box<dyn Error>> {
    verify_signed_base_distribution(
        #[cfg(target_os = "linux")]
        None,
    )
    .await
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires disposable PostgreSQL and native execution mTLS fixtures"]
async fn postgres_native_health_handoff_records_healthy_without_active()
-> Result<(), Box<dyn Error>> {
    verify_signed_base_distribution(Some(native_handoff::Fixture::from_env()?)).await
}

async fn verify_signed_base_distribution(
    #[cfg(target_os = "linux")] native: Option<native_handoff::Fixture>,
) -> Result<(), Box<dyn Error>> {
    let admin_url = std::env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")?;
    #[cfg(target_os = "linux")]
    let artifact_digest = native.as_ref().map(|fixture| fixture.digest.clone());
    #[cfg(not(target_os = "linux"))]
    let artifact_digest = None;
    let (binding, public_key) =
        signed_base_distribution(artifact_digest.unwrap_or_else(|| test_digest('2')))?;
    let receipt = binding
        .bootstrap_receipt
        .as_ref()
        .ok_or("missing signed receipt")?;
    let release_id = receipt.payload.distribution_release_id;
    let digest = receipt.digest()?;
    let composition = InstallComposition {
        revision: receipt.payload.host_composition_revision.clone(),
        hash: receipt.payload.host_composition_hash.clone(),
    };
    let name = unique_postgres_database_name("rustok_signed_base");
    let db_url = postgres_database_url(&admin_url, &name);
    let plan = InstallPlan::production_minimal(
        InstancePlacement::new("."),
        SecretValue::Plaintext {
            value: db_url.clone(),
        },
        TenantBootstrap {
            slug: "installer".into(),
            name: "Installer".into(),
        },
        AdminBootstrap {
            email: "installer@example.com".into(),
            password: SecretValue::Plaintext {
                value: "unused-fixture-password".into(),
            },
        },
        composition,
        binding.clone(),
    );

    let admin = connect_postgres(&admin_url).await?;
    create_postgres_database(&admin, &name).await?;
    let result: Result<(), Box<dyn Error>> = async {
        let db = connect_postgres(&db_url).await?;
        let ports = SeaOrmInstallerPorts;
        ports.apply_owner_schema(&db).await?;
        assert_postgres_table_missing(&db, "users").await?;

        let mut tampered = plan.clone();
        tampered
            .topology
            .distribution
            .as_mut()
            .and_then(|distribution| distribution.bootstrap_receipt.as_mut())
            .ok_or("missing receipt to tamper with")?
            .payload
            .data_contract_digest = test_digest('f');
        let error = ports
            .import_base_distribution(&db, &tampered, Some(&public_key))
            .await
            .err()
            .ok_or("owner admitted a tampered signed receipt")?;
        if !error.to_string().contains("verification") {
            return Err(error.into());
        }

        let imported = ports
            .import_base_distribution(&db, &plan, Some(&public_key))
            .await?
            .ok_or("owner did not import the signed release")?;
        if !imported.created
            || imported.receipt_digest != digest
            || imported.preparation_id != binding.preparation_id
            || imported.distribution_release_id != release_id
            || imported.release_revision != 1
        {
            return Err(format!("unexpected base distribution import {imported:?}").into());
        }
        let before = resolve_static_distribution_install_binding(&db, release_id).await?;
        if before.preparation_id != binding.preparation_id
            || before.distribution_release_id != release_id
            || before.bundle_reference != binding.bundle_reference
            || before.bundle_root_digest != binding.bundle_root_digest
            || before.role_set_digest != binding.role_set_digest
            || before.roles != binding.roles
        {
            return Err(
                "owner returned a different binding from the signed base distribution".into(),
            );
        }
        assert_postgres_table_missing(&db, "users").await?;

        ports.apply_remaining_schema(&db).await?;
        let journal: Vec<_> = Migrator::get_migration_models(&db)
            .await?
            .into_iter()
            .map(|row| row.version)
            .collect();
        validate_journal(&journal, Migrator::inventory()?.migrations())?;
        let preflight = InstallDistributionPreparationRequest {
            session_id: Uuid::new_v4(),
            placement: plan.placement.clone(),
            topology: plan.topology.clone(),
            plan_checksum: rustok_installer::checksum_json(
                &rustok_installer::redact_install_plan(&plan),
            )?,
        };
        let preparation = InstallDistributionPreparation {
            request_checksum: preflight.checksum()?,
            staging_reference: "fixture:staged".into(),
            recovery_point_reference: "fixture:recovery".into(),
        };
        let install_request =
            distribution_deployment_request(&plan, &preflight, preparation, Uuid::new_v4())?;
        let command = ModuleStaticDistributionRolloutRequest {
            distribution_release_id: release_id,
            expected_release_state_revision: 1,
            expected_distribution_release_revision: 1,
            expected_rollout_state_revision: 0,
            policy_revision: "fixture".into(),
            installer_preparation_digest: None,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: None,
                trace_id: "fixture-install".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        };
        let command =
            rustok_installer_persistence::bind_install_rollout_command(&install_request, command)?;
        let modules = ModuleControlPlane::new(db.clone());
        let agent = modules.static_distribution_agent();
        let owner = modules.static_distribution_rollout(
            FixtureAuthority(command.context.actor_id),
            MonolithFixtureTopology,
        );
        let mut different_preparation = install_request.clone();
        different_preparation.preparation.recovery_point_reference =
            "fixture:different-recovery".into();
        let mismatched = observe_install_distribution_deployment(
            &owner,
            &different_preparation,
            command.clone(),
        )
        .await
        .expect_err("a bound command cannot be redirected to another recovery point");
        assert!(
            mismatched
                .to_string()
                .contains("different staging or recovery evidence")
        );
        let missing_rollout =
            observe_install_distribution_deployment(&owner, &install_request, command.clone())
                .await
                .expect_err("a signed and admitted release is not observed rollout evidence");
        assert!(
            missing_rollout
                .to_string()
                .contains("rollout command has not been recorded")
        );

        let replay = ports
            .import_base_distribution(&db, &plan, Some(&public_key))
            .await?
            .ok_or("missing signed import replay")?;
        if replay
            != (rustok_modules::ModuleStaticDistributionBootstrapImportReceipt {
                created: false,
                ..imported
            })
            || resolve_static_distribution_install_binding(&db, release_id).await? != before
        {
            return Err("schema completion changed the signed import or its binding".into());
        }
        let submitted =
            submit_install_distribution_rollout(&owner, &install_request, command.clone()).await?;
        assert!(submitted.created);
        // Discard the bound copy to exercise the durable replay check as well
        // as the adapter's early rejection of a changed bound command.
        let mut retry = command.clone();
        retry.installer_preparation_digest = None;
        let mismatch = submit_install_distribution_rollout(&owner, &different_preparation, retry)
            .await
            .expect_err("the recorded operation must reject changed recovery evidence");
        assert!(
            mismatch.to_string().contains("idempotency"),
            "changed evidence must fail as an idempotency conflict, got: {mismatch}"
        );
        let in_flight_replay =
            submit_install_distribution_rollout(&owner, &install_request, command.clone()).await?;
        assert_eq!(
            in_flight_replay,
            ModuleStaticDistributionRolloutReceipt {
                created: false,
                ..submitted.clone()
            }
        );
        for (phase, status) in [
            (
                ModuleReconciliationPhase::Prepared,
                ModuleStaticDistributionRolloutStatus::Preparing,
            ),
            (
                ModuleReconciliationPhase::Healthy,
                ModuleStaticDistributionRolloutStatus::Preparing,
            ),
            (
                ModuleReconciliationPhase::Active,
                ModuleStaticDistributionRolloutStatus::Activating,
            ),
        ] {
            assert!(
                observe_install_distribution_deployment(&owner, &install_request, command.clone())
                    .await?
                    .is_none()
            );
            #[cfg(target_os = "linux")]
            if phase == ModuleReconciliationPhase::Healthy
                && let Some(fixture) = native.as_ref()
            {
                let (claim_id, receipt) =
                    fixture.verify(agent.clone(), submitted.rollout_id).await?;
                let rollout = owner.get(submitted.rollout_id).await?;
                assert_eq!(
                    rollout.status,
                    ModuleStaticDistributionRolloutStatus::Activating
                );
                assert_eq!(receipt.rollout_status, rollout.status);
                let [assignment] = rollout.assignments.as_slice() else {
                    return Err("expected one monolith from owner".into());
                };
                assert_eq!(assignment.phase, ModuleReconciliationPhase::Healthy);
                assert_eq!(
                    assignment.observation_revision,
                    receipt.observation_revision
                );
                assert!(assignment.active_claim_id.is_none());
                let evidence = assignment
                    .health_evidence
                    .as_ref()
                    .ok_or("missing health evidence")?;
                assert_eq!(
                    evidence.reference,
                    format!("native-serving-readiness:v1:{claim_id}")
                );
                assert!(evidence.digest.starts_with("sha256:"));
                // A durable Healthy report is deliberately insufficient for an
                // installer receipt. No workers or traffic were switched.
                assert!(
                    observe_install_distribution_deployment(
                        &owner,
                        &install_request,
                        command.clone()
                    )
                    .await?
                    .is_none()
                );
                db.close().await?;
                return Ok(());
            }

            let claim = ModuleStaticDistributionAssignmentClaimCommand {
                node_id: FIXTURE_NODE.into(),
                agent_id: FIXTURE_AGENT.into(),
            };
            let work = if phase == ModuleReconciliationPhase::Prepared {
                let work = agent
                    .claim_preparation(claim.clone())
                    .await?
                    .ok_or("owner did not give the pending role to the preparer")?;
                assert_eq!(agent.claim_preparation(claim).await?.as_ref(), Some(&work));
                work
            } else {
                assert!(
                    agent.claim_preparation(claim.clone()).await?.is_none(),
                    "the preparer must not claim a role once its bytes are prepared"
                );
                let work = agent
                    .claim_assignment(claim.clone())
                    .await?
                    .ok_or("owner did not issue the next role action")?;
                assert_eq!(agent.claim_assignment(claim).await?.as_ref(), Some(&work));
                work
            };
            let heartbeat = ModuleStaticDistributionAssignmentHeartbeatCommand {
                claim_id: work.claim_id,
                agent_id: FIXTURE_AGENT.into(),
            };
            assert!(matches!(
                agent
                    .heartbeat_assignment(ModuleStaticDistributionAssignmentHeartbeatCommand {
                        agent_id: "different-agent".into(),
                        ..heartbeat.clone()
                    })
                    .await,
                Err(ModuleStaticDistributionRolloutError::ClaimConflict)
            ));
            let renewed = agent.heartbeat_assignment(heartbeat).await?;
            assert_eq!(renewed.claim_id, work.claim_id);
            assert!(renewed.lease_expires_at >= work.lease_expires_at);
            assert!(renewed.lease_checked_at < renewed.lease_expires_at);
            assert!(
                renewed
                    .remaining_window()
                    .is_some_and(|window| { window > std::time::Duration::from_secs(290) })
            );
            assert_eq!(work.rollout.status, status);
            assert_eq!(work.assignment.role, ModuleStaticDistributionRole::Monolith);
            let report = ModuleStaticDistributionAssignmentReport {
                claim_id: work.claim_id,
                rollout_id: work.rollout.rollout_id,
                node_id: work.assignment.node_id,
                role: work.assignment.role,
                candidate_artifact_digest: work.assignment.candidate_artifact_digest,
                expected_observation_revision: work.expected_observation_revision,
                phase,
                distribution_release_id: work.rollout.distribution_release_id,
                distribution_release_revision: work.rollout.distribution_release_revision,
                composition_revision: work.rollout.composition_revision,
                composition_digest: work.rollout.composition_digest,
                bundle_root_digest: work.rollout.bundle_root_digest,
                role_set_digest: work.rollout.role_set_digest,
                policy_revision: work.rollout.policy_revision,
                executor_mode: work.rollout.executor_mode,
                health_evidence: (phase != ModuleReconciliationPhase::Prepared).then(|| {
                    ModuleReconciliationEvidence {
                        reference: "fixture:monolith-observation".into(),
                        digest: test_digest('e'),
                    }
                }),
                failure: None,
                agent_id: FIXTURE_AGENT.into(),
                idempotency_key: Uuid::new_v4(),
            };
            if phase == ModuleReconciliationPhase::Healthy {
                let unrelated_claim = ModuleStaticDistributionAssignmentReport {
                    claim_id: Uuid::new_v4(),
                    idempotency_key: Uuid::new_v4(),
                    ..report.clone()
                };
                assert!(matches!(
                    agent.report_assignment(unrelated_claim).await,
                    Err(ModuleStaticDistributionRolloutError::ClaimConflict)
                ));
                let premature_active = ModuleStaticDistributionAssignmentReport {
                    phase: ModuleReconciliationPhase::Active,
                    idempotency_key: Uuid::new_v4(),
                    ..report.clone()
                };
                assert!(matches!(
                    agent.report_assignment(premature_active).await,
                    Err(ModuleStaticDistributionRolloutError::InvalidTransition)
                ));
            }
            let mut first_report = agent.report_assignment(report.clone()).await?;
            assert!(first_report.created);
            let replayed_report = agent.report_assignment(report).await?;
            first_report.created = false;
            assert_eq!(replayed_report, first_report);
        }
        let observed =
            observe_install_distribution_deployment(&owner, &install_request, command.clone())
                .await?
                .ok_or("active monolith was not projected into the installer receipt")?;
        assert_eq!(observed.rollout_id, submitted.rollout_id);
        assert_eq!(observed.distribution, install_request.distribution);
        assert_eq!(observed.observations.len(), 1);
        assert_eq!(
            observed.observations[0].health_evidence_reference,
            "fixture:monolith-observation"
        );
        let retry = submit_install_distribution_rollout(&owner, &install_request, command).await?;
        assert!(!retry.created);
        assert_eq!(retry.rollout_id, submitted.rollout_id);

        db.close().await?;
        Ok(())
    }
    .await;

    let cleanup = drop_postgres_database_if_exists(&admin, &name).await;
    match (result, cleanup) {
        (Err(error), Err(cleanup)) => Err(format!("{error}; database cleanup: {cleanup}").into()),
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(error)) => Err(error.into()),
        (Ok(()), Ok(())) => Ok(()),
    }
}

const FIXTURE_NODE: &str = "b87f44ff-02ab-4dd7-b686-b4022d36c0dd";
const FIXTURE_AGENT: &str = "fixture-monolith-agent";

struct FixtureAuthority(Uuid);

fn fixture_scope(authorized: bool) -> Result<(), ModuleStaticDistributionRolloutError> {
    if authorized {
        Ok(())
    } else {
        Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "outside fixture scope".into(),
        ))
    }
}

#[async_trait]
impl ModuleStaticDistributionRolloutAuthorizer for FixtureAuthority {
    async fn authorize_request(
        &self,
        command: &ModuleStaticDistributionRolloutRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        fixture_scope(command.context.actor_id == self.0)
    }

    async fn authorize_report(
        &self,
        command: &ModuleStaticDistributionAssignmentReport,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        fixture_scope(command.node_id == FIXTURE_NODE && command.agent_id == FIXTURE_AGENT)
    }

    async fn authorize_assignment_claim(
        &self,
        command: &ModuleStaticDistributionAssignmentClaimCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        fixture_scope(command.node_id == FIXTURE_NODE && command.agent_id == FIXTURE_AGENT)
    }

    async fn authorize_assignment_heartbeat(
        &self,
        _: &ModuleStaticDistributionAssignmentHeartbeatCommand,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        fixture_scope(false)
    }

    async fn authorize_recovery(
        &self,
        _: &ModuleStaticDistributionRecoveryRequest,
    ) -> Result<(), ModuleStaticDistributionRolloutError> {
        fixture_scope(false)
    }
}

struct MonolithFixtureTopology;

#[async_trait]
impl ModuleStaticDistributionTopologyResolver for MonolithFixtureTopology {
    async fn resolve(
        &self,
        release: &ModuleStaticDistributionRelease,
        _: &str,
    ) -> Result<
        ModuleStaticDistributionTopologySnapshot,
        ModuleStaticDistributionTopologyResolveError,
    > {
        let roles = &release.evidence.roles;
        let [role] = roles.as_slice() else {
            return Err(ModuleStaticDistributionTopologyResolveError::Unavailable(
                "expected exactly one fixture role".into(),
            ));
        };
        let topology_reference = "fixture:monolith".to_string();
        let assignments = vec![ModuleStaticDistributionAssignment {
            node_id: FIXTURE_NODE.into(),
            role: role.role,
            candidate_artifact_digest: role.artifact_digest.clone(),
        }];
        let topology_digest =
            module_static_distribution_topology_digest(&topology_reference, &assignments).map_err(
                |error| ModuleStaticDistributionTopologyResolveError::Store(error.to_string()),
            )?;
        Ok(ModuleStaticDistributionTopologySnapshot {
            topology_reference,
            topology_digest,
            assignments,
        })
    }
}

fn signed_base_distribution(
    artifact_digest: String,
) -> Result<(InstallDistributionBinding, String), Box<dyn Error>> {
    let key = SigningKey::from_bytes(&[7; 32]);
    let public_key = key.verifying_key().to_bytes();
    let platform_source_digest = test_digest('1');
    let platform_source_reference = format!("cas://{platform_source_digest}");
    let toolchain_digest = test_digest('3');
    let build_target = "x86_64-unknown-linux-gnu";
    let source_digest = test_digest('9');
    let items = vec![ModuleStaticDistributionItem {
        promotion_id: Uuid::new_v4(),
        promotion_revision: 1,
        release_id: "fixture@0.1.0".into(),
        module_slug: "fixture".into(),
        module_version: "0.1.0".into(),
        cargo_package: "rustok-fixture".into(),
        entry_type: "FixtureModule".into(),
        source_reference: format!("cas://{source_digest}"),
        source_digest,
        dependency_lock_digest: test_digest('a'),
        executor_mode: ModuleStaticDistributionExecutorMode::StaticNative,
    }];
    let roles = vec![ModuleStaticDistributionRoleArtifact {
        role: ModuleStaticDistributionRole::Monolith,
        artifact_digest,
    }];
    let bundle_root_digest = test_digest('b');
    let now = Utc::now();
    let payload = ModuleStaticDistributionBootstrapReceiptPayload {
        contract: MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT.into(),
        preparation_id: Uuid::new_v4(),
        distribution_release_id: Uuid::new_v4(),
        host_composition_revision: "test-distribution@1".into(),
        host_composition_hash: "a".repeat(64),
        preparation: ModuleStaticDistributionBootstrapPreparation {
            composition_revision: 1,
            composition_digest: module_static_distribution_composition_digest(
                &platform_source_reference,
                &platform_source_digest,
                &toolchain_digest,
                build_target,
                &items,
            )?,
            platform_source_reference,
            platform_source_digest,
            toolchain_digest,
            build_target: build_target.into(),
            items,
            evidence: ModuleStaticDistributionBuildEvidence {
                bundle_reference: format!("registry.example/rustok/base@{bundle_root_digest}"),
                bundle_root_digest,
                role_set_digest: ModuleStaticDistributionBuildEvidence::role_set_digest(&roles)?,
                roles,
                sbom_reference: "oci://base/sbom".into(),
                sbom_digest: test_digest('4'),
                provenance_reference: "oci://base/provenance".into(),
                provenance_digest: test_digest('5'),
                signature_reference: "oci://base/signature".into(),
                signature_digest: test_digest('6'),
                test_evidence_reference: "oci://base/tests".into(),
                test_evidence_digest: test_digest('7'),
            },
            admission: ModuleStaticDistributionReleaseAdmission {
                verifier_identity: "bootstrap-signer-fixture".into(),
                policy_revision: "policy@1".into(),
                evidence_reference: "oci://base/admission".into(),
                evidence_digest: test_digest('8'),
                signature_verified: true,
                provenance_verified: true,
                sbom_verified: true,
                test_evidence_verified: true,
                dependency_policy_verified: true,
            },
        },
        migration_plan_digest: test_digest('d'),
        data_contract_digest: test_digest('e'),
        signer_key_digest: format!("sha256:{}", hex::encode(Sha256::digest(public_key))),
        issued_at: now - Duration::minutes(1),
        expires_at: now + Duration::hours(1),
    };
    let signature = key.sign(&rustok_api::manifest_hash::canonical_json_bytes(&payload)?);
    let receipt = ModuleStaticDistributionBootstrapReceipt {
        payload,
        signature: STANDARD.encode(signature.to_bytes()),
    };
    let public_key = STANDARD.encode(public_key);
    let bytes = serde_json::to_vec(&receipt)?;
    let path = std::env::temp_dir().join(format!("rustok-signed-base-{}.json", Uuid::new_v4()));
    let mut file = std::fs::File::create_new(&path)?;
    let written = file.write_all(&bytes);
    drop(file);
    let loaded = written
        .map_err(Into::<Box<dyn Error>>::into)
        .and_then(
            |()| Ok(load_base_distribution_receipt(&path, &public_key, now)?.into_binding()?),
        );
    std::fs::remove_file(&path)?;
    Ok((loaded?, public_key))
}

fn test_digest(digit: char) -> String {
    format!("sha256:{}", digit.to_string().repeat(64))
}
