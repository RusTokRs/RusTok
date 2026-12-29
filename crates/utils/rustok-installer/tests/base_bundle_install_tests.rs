use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use rustok_installer::{
    AdminBootstrap, InstallAdminOutcome, InstallAdminPort, InstallApplyOptions,
    InstallBootstrapPort, InstallComposition, InstallDatabasePort, InstallDatabaseReady,
    InstallDemoOutcome, InstallDemoPort, InstallDeploymentPort, InstallDistributionBinding,
    InstallDistributionDeployment, InstallDistributionDeploymentRequest,
    InstallDistributionPreparation, InstallDistributionPreparationRequest, InstallExecutionError,
    InstallPersistencePort, InstallPlan, InstallReceipt, InstallReceiptRecord,
    InstallRoleDeploymentObservation, InstallSchemaPort, InstallSeedOutcome, InstallSeedPort,
    InstallSessionRecord, InstallState, InstallStep, InstallTopology, InstallTopologyMode,
    InstallVerificationOutcome, InstallVerificationPort, InstancePlacement, SecretRef, SecretValue,
    TenantBootstrap, execute_install_apply,
};
use uuid::Uuid;

#[derive(Default)]
struct TestPorts {
    database_prepared: AtomicBool,
    preparation_verified: AtomicBool,
    mismatched_preparation: bool,
    mismatched_runtime_target: bool,
    owner_schema_applied: AtomicBool,
    remaining_schema_applied: AtomicBool,
    readbacks: AtomicUsize,
    fail_at_readback: usize,
    provide_signed_import: bool,
    provide_signed_readback: bool,
    mismatch_readback_at: usize,
    await_bootstrap_expiry: bool,
    await_bootstrap_expiry_at_confirmation: bool,
    pub states: Mutex<Vec<InstallState>>,
    pub receipts: Mutex<Vec<InstallReceipt>>,
    pub fail_at_bootstrap: Mutex<bool>,
    pub fail_at_seed: Mutex<bool>,
    pub fail_at_deployment: Mutex<bool>,
    pub tenant_id: Mutex<Option<Uuid>>,
    pub lock_owner: Mutex<Option<String>>,
    pub verified_ids: Mutex<Option<(Uuid, Uuid)>>,
    pub verified_modules: Mutex<Option<Vec<String>>>,
}

#[async_trait]
impl InstallDatabasePort for TestPorts {
    type Runtime = ();

    async fn prepare_database(
        &self,
        _plan: &InstallPlan,
        _database_url: &str,
        _options: &InstallApplyOptions,
    ) -> Result<InstallDatabaseReady<Self::Runtime>, InstallExecutionError> {
        assert!(self.preparation_verified.load(Ordering::Relaxed));
        self.database_prepared.store(true, Ordering::Relaxed);
        Ok(InstallDatabaseReady {
            runtime: (),
            database_name: Some("rustok_test".to_string()),
            created_database: true,
        })
    }
}

#[async_trait]
impl InstallSchemaPort<()> for TestPorts {
    async fn apply_owner_schema(&self, _runtime: &()) -> Result<(), InstallExecutionError> {
        self.owner_schema_applied.store(true, Ordering::Relaxed);
        Ok(())
    }

    async fn apply_remaining_schema(&self, _runtime: &()) -> Result<(), InstallExecutionError> {
        self.remaining_schema_applied.store(true, Ordering::Relaxed);
        Ok(())
    }
}

#[async_trait]
impl InstallBootstrapPort<()> for TestPorts {
    async fn import_base_distribution(
        &self,
        _runtime: &(),
        plan: &InstallPlan,
        _public_key_base64: Option<&str>,
    ) -> Result<
        Option<rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
        InstallExecutionError,
    > {
        if *self.fail_at_bootstrap.lock().unwrap() {
            return Err(InstallExecutionError::new(
                "simulated bootstrap import failure",
            ));
        }
        if self.provide_signed_import {
            let receipt = plan
                .topology
                .distribution
                .as_ref()
                .unwrap()
                .bootstrap_receipt
                .as_deref()
                .unwrap();
            return Ok(Some(
                rustok_modules::ModuleStaticDistributionBootstrapImportReceipt {
                    preparation_id: receipt.payload.preparation_id,
                    distribution_release_id: receipt.payload.distribution_release_id,
                    release_revision: 1,
                    receipt_digest: receipt.digest().unwrap(),
                    created: true,
                },
            ));
        }
        Ok(None)
    }

    async fn verify_imported_base_distribution(
        &self,
        _runtime: &(),
        plan: &InstallPlan,
        _public_key_base64: Option<&str>,
        imported: Option<&rustok_modules::ModuleStaticDistributionBootstrapImportReceipt>,
    ) -> Result<Option<rustok_modules::ModuleStaticDistributionInstallBinding>, InstallExecutionError>
    {
        assert!(self.remaining_schema_applied.load(Ordering::Relaxed));
        assert_eq!(imported.is_some(), self.provide_signed_import);
        let readback = self.readbacks.fetch_add(1, Ordering::Relaxed) + 1;
        if self.fail_at_readback == readback {
            return Err(InstallExecutionError::new(
                "simulated owner readback refusal",
            ));
        }
        if self.provide_signed_readback {
            let binding = plan.topology.distribution.as_ref().unwrap();
            return Ok(Some(
                rustok_modules::ModuleStaticDistributionInstallBinding {
                    preparation_id: binding.preparation_id,
                    distribution_release_id: if self.mismatch_readback_at == readback {
                        Uuid::new_v4()
                    } else {
                        binding.distribution_release_id
                    },
                    bundle_reference: binding.bundle_reference.clone(),
                    bundle_root_digest: binding.bundle_root_digest.clone(),
                    role_set_digest: binding.role_set_digest.clone(),
                    roles: binding.roles.clone(),
                },
            ));
        }
        Ok(None)
    }
}

#[async_trait]
impl InstallPersistencePort<()> for TestPorts {
    async fn create_session(
        &self,
        _runtime: &(),
        session_id: Uuid,
        _plan: &InstallPlan,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        Ok(InstallSessionRecord {
            id: session_id,
            tenant_id: *self.tenant_id.lock().unwrap(),
            status: "draft".to_string(),
            attempt_generation: 0,
            lock_owner: self.lock_owner.lock().unwrap().clone(),
            lock_expires_at: None,
        })
    }

    async fn acquire_lock(
        &self,
        _runtime: &(),
        session: InstallSessionRecord,
        owner: &str,
        _ttl_secs: i64,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        *self.lock_owner.lock().unwrap() = Some(owner.to_string());
        Ok(InstallSessionRecord {
            attempt_generation: session.attempt_generation + 1,
            lock_owner: Some(owner.to_string()),
            ..session
        })
    }

    async fn record_receipt(
        &self,
        _runtime: &(),
        _session: &InstallSessionRecord,
        receipt: &InstallReceipt,
    ) -> Result<InstallReceiptRecord, InstallExecutionError> {
        self.receipts.lock().unwrap().push(receipt.clone());
        Ok(InstallReceiptRecord {
            id: Uuid::new_v4(),
            input_checksum: receipt.input_checksum.clone(),
        })
    }

    async fn set_state(
        &self,
        _runtime: &(),
        session: &InstallSessionRecord,
        state: InstallState,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        self.states.lock().unwrap().push(state);
        let status = serde_json::to_value(state)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| format!("{state:?}").to_lowercase());
        Ok(InstallSessionRecord {
            id: session.id,
            tenant_id: *self.tenant_id.lock().unwrap(),
            status,
            attempt_generation: session.attempt_generation,
            lock_owner: self.lock_owner.lock().unwrap().clone(),
            lock_expires_at: None,
        })
    }

    async fn set_tenant_id(
        &self,
        _runtime: &(),
        session: &InstallSessionRecord,
        tenant_id: Uuid,
    ) -> Result<InstallSessionRecord, InstallExecutionError> {
        *self.tenant_id.lock().unwrap() = Some(tenant_id);
        Ok(InstallSessionRecord {
            id: session.id,
            tenant_id: Some(tenant_id),
            status: session.status.clone(),
            attempt_generation: session.attempt_generation,
            lock_owner: self.lock_owner.lock().unwrap().clone(),
            lock_expires_at: None,
        })
    }
}

#[async_trait]
impl InstallSeedPort<()> for TestPorts {
    async fn apply_seed(
        &self,
        _runtime: &(),
        plan: &InstallPlan,
    ) -> Result<InstallSeedOutcome, InstallExecutionError> {
        assert_eq!(self.readbacks.load(Ordering::Relaxed), 1);
        if *self.fail_at_seed.lock().unwrap() {
            return Err(InstallExecutionError::new("simulated seed error"));
        }
        Ok(InstallSeedOutcome {
            tenant_id: Uuid::from_u128(200),
            tenant_slug: "main".to_string(),
            tenant_created: true,
            enabled_modules: vec!["content".to_string(), "commerce".to_string()],
            disabled_modules: plan.modules.disable.clone(),
            demo_customer_created: false,
        })
    }
}

#[async_trait]
impl InstallAdminPort<()> for TestPorts {
    async fn provision_admin(
        &self,
        _runtime: &(),
        _plan: &InstallPlan,
        _tenant_id: Uuid,
        _password: &str,
    ) -> Result<InstallAdminOutcome, InstallExecutionError> {
        Ok(InstallAdminOutcome {
            user_id: Uuid::from_u128(300),
            email: "admin@example.com".to_string(),
            created: true,
        })
    }
}

#[async_trait]
impl InstallDemoPort<()> for TestPorts {
    fn supports_demo_import(&self) -> bool {
        true
    }
    async fn import_demo(
        &self,
        _runtime: &(),
        verified: &InstallVerificationOutcome,
    ) -> Result<InstallDemoOutcome, InstallExecutionError> {
        assert_eq!(verified.admin_user_id, Uuid::from_u128(300));
        assert_eq!(verified.tenant_id, Uuid::from_u128(200));
        Ok(InstallDemoOutcome {
            eligible_modules: verified
                .enabled_modules
                .iter()
                .filter(|module| module.as_str() == "content")
                .cloned()
                .collect(),
            report: serde_json::json!({"demo_rows": 1}),
        })
    }
}

#[async_trait]
impl InstallVerificationPort<()> for TestPorts {
    async fn verify_installation(
        &self,
        _runtime: &(),
        _plan: &InstallPlan,
        tenant_id: Uuid,
    ) -> Result<InstallVerificationOutcome, InstallExecutionError> {
        let (tenant_id, admin_user_id) = self
            .verified_ids
            .lock()
            .unwrap()
            .unwrap_or((tenant_id, Uuid::from_u128(300)));
        Ok(InstallVerificationOutcome {
            tenant_id,
            tenant_slug: "main".to_string(),
            admin_user_id,
            enabled_modules: self
                .verified_modules
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| vec!["content".into(), "commerce".into()]),
        })
    }
}

async fn wait_for_bootstrap_expiry(request: &InstallDistributionPreparationRequest) {
    let deadline = request
        .topology
        .distribution
        .as_ref()
        .unwrap()
        .bootstrap_receipt
        .as_deref()
        .unwrap()
        .payload
        .expires_at;
    let remaining = (deadline - chrono::Utc::now()).to_std().unwrap_or_default();
    tokio::time::sleep(remaining + std::time::Duration::from_millis(100)).await;
}

#[async_trait]
impl InstallDeploymentPort<()> for TestPorts {
    fn supports_distribution_deployment(&self) -> bool {
        true
    }

    async fn verify_distribution_preparation(
        &self,
        request: &InstallDistributionPreparationRequest,
        _database_url: &str,
    ) -> Result<InstallDistributionPreparation, InstallExecutionError> {
        assert!(!self.database_prepared.load(Ordering::Relaxed));
        self.preparation_verified.store(true, Ordering::Relaxed);
        if self.await_bootstrap_expiry {
            wait_for_bootstrap_expiry(request).await;
        }
        Ok(InstallDistributionPreparation {
            request_checksum: if self.mismatched_preparation {
                "different-plan".into()
            } else {
                request.checksum()?
            },
            staging_reference: "controller:all-roles-staged".into(),
            recovery_point_reference: "controller:recovery-point".into(),
        })
    }

    async fn confirm_distribution_target(
        &self,
        _runtime: &(),
        request: &InstallDistributionPreparationRequest,
        preparation: &InstallDistributionPreparation,
    ) -> Result<(), InstallExecutionError> {
        assert!(self.database_prepared.load(Ordering::Relaxed));
        assert_eq!(preparation.request_checksum, request.checksum()?);
        if self.mismatched_runtime_target {
            return Err(InstallExecutionError::new(
                "prepared database identity changed",
            ));
        }
        if self.await_bootstrap_expiry_at_confirmation {
            wait_for_bootstrap_expiry(request).await;
        }
        Ok(())
    }

    async fn deploy_distribution(
        &self,
        _runtime: &(),
        request: InstallDistributionDeploymentRequest,
    ) -> Result<InstallDistributionDeployment, InstallExecutionError> {
        assert_eq!(self.readbacks.load(Ordering::Relaxed), 2);
        assert_eq!(
            request.preparation.staging_reference,
            "controller:all-roles-staged"
        );
        assert_eq!(
            request.preparation.recovery_point_reference,
            "controller:recovery-point"
        );
        if *self.fail_at_deployment.lock().unwrap() {
            return Err(InstallExecutionError::new(
                "simulated deployment rollout failure",
            ));
        }

        let observations = request
            .roles
            .iter()
            .map(|assignment| InstallRoleDeploymentObservation {
                role: assignment.role,
                surfaces: assignment.surfaces.clone(),
                artifact_digest: request
                    .distribution
                    .roles
                    .iter()
                    .find(|artifact| artifact.role == assignment.role.static_distribution_role())
                    .expect("role must exist in bundle")
                    .artifact_digest
                    .clone(),
                health_evidence_reference: format!("probe://healthy/{}", assignment.role.as_str()),
            })
            .collect();

        Ok(InstallDistributionDeployment {
            composition: request.composition.clone(),
            distribution: request.distribution.clone(),
            rollout_id: Uuid::new_v4(),
            deployment_reference: "owner-rollout:candidate-001".to_string(),
            observations,
        })
    }
}

fn ensure_test_env_secrets() {
    // SAFETY: In tests, setting static environment variables for secret resolution is safe.
    unsafe {
        std::env::set_var("DATABASE_URL", "sqlite::memory:");
        std::env::set_var("ADMIN_PASSWORD", "SuperSecret123!");
    }
}

fn sample_plan(root: &std::path::Path) -> InstallPlan {
    ensure_test_env_secrets();

    let roles = [
        (
            rustok_modules::ModuleStaticDistributionRole::Api,
            format!("sha256:{}", "1".repeat(64)),
        ),
        (
            rustok_modules::ModuleStaticDistributionRole::AdminSsr,
            format!("sha256:{}", "2".repeat(64)),
        ),
        (
            rustok_modules::ModuleStaticDistributionRole::StorefrontSsr,
            format!("sha256:{}", "3".repeat(64)),
        ),
        (
            rustok_modules::ModuleStaticDistributionRole::Worker,
            format!("sha256:{}", "4".repeat(64)),
        ),
    ]
    .into_iter()
    .map(
        |(role, artifact_digest)| rustok_modules::ModuleStaticDistributionRoleArtifact {
            role,
            artifact_digest,
        },
    )
    .collect::<Vec<_>>();

    let distribution = InstallDistributionBinding {
        preparation_id: Uuid::from_u128(1),
        distribution_release_id: Uuid::from_u128(2),
        bundle_reference: format!("registry.example/rustok/base@sha256:{}", "a".repeat(64)),
        bundle_root_digest: format!("sha256:{}", "a".repeat(64)),
        role_set_digest: rustok_modules::ModuleStaticDistributionBuildEvidence::role_set_digest(
            &roles,
        )
        .unwrap(),
        roles,
        bootstrap_receipt: None,
    };

    let mut plan = InstallPlan::production_minimal(
        InstancePlacement::new(root.display().to_string()),
        SecretValue::Reference {
            reference: SecretRef {
                backend: "env".to_string(),
                key: "DATABASE_URL".to_string(),
            },
        },
        TenantBootstrap {
            slug: "main".to_string(),
            name: "Main".to_string(),
        },
        AdminBootstrap {
            email: "admin@example.com".to_string(),
            password: SecretValue::Reference {
                reference: SecretRef {
                    backend: "env".to_string(),
                    key: "ADMIN_PASSWORD".to_string(),
                },
            },
        },
        InstallComposition {
            revision: "distribution@1".to_string(),
            hash: "a".repeat(64),
        },
        distribution.clone(),
    );
    plan.topology = InstallTopology::for_mode(InstallTopologyMode::Distributed)
        .bind_composition("distribution@1".to_string(), "a".repeat(64))
        .bind_distribution(distribution);
    plan
}

fn cleanup_temp_dir(path: &std::path::Path) {
    if let Err(error) = std::fs::remove_dir_all(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        panic!(
            "failed to remove temporary install test directory {}: {error}",
            path.display()
        );
    }
}

#[tokio::test]
async fn invalid_prerequisites_do_not_prepare_the_root_or_database() {
    for (case, expected) in [
        ("nil-session", "installer session ID must not be nil"),
        ("database", "failed to read database URL secret file"),
        ("admin", "failed to read admin password secret file"),
    ] {
        let root = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut plan = sample_plan(&root);
        let missing_secret = || SecretValue::Reference {
            reference: SecretRef {
                backend: "file".into(),
                key: root.join("missing-secret").display().to_string(),
            },
        };
        let session_id = match case {
            "database" => {
                plan.database.url = missing_secret();
                None
            }
            "admin" => {
                plan.admin.password = missing_secret();
                None
            }
            _ => Some(Uuid::nil()),
        };
        let ports = TestPorts::default();
        let options = InstallApplyOptions {
            session_id,
            ..Default::default()
        };
        let error = execute_install_apply(&ports, plan, options)
            .await
            .unwrap_err();
        assert!(error.to_string().contains(expected), "{case}: {error}");
        assert!(!error.requires_recovery(), "{case}");
        assert!(!ports.database_prepared.load(Ordering::Relaxed), "{case}");
        assert!(ports.receipts.lock().unwrap().is_empty(), "{case}");
        assert!(std::fs::read_dir(&root).unwrap().next().is_none(), "{case}");
        cleanup_temp_dir(&root);
    }
}

#[tokio::test]
async fn production_rejects_invalid_resolved_secret_values_before_any_target_write() {
    for (field, value, code) in [
        ("admin.password", "admin12345", "sample_secret"),
        (
            "database.url",
            "postgres://postgres:postgres@localhost/rustok",
            "sample_secret",
        ),
        ("admin.password", "   ", "empty_secret"),
        ("database.url", "   ", "empty_secret"),
    ] {
        let temp = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp).unwrap();
        let root = temp.join("instance");
        let file = temp.join("secret");
        std::fs::write(&file, value).unwrap();
        let mut plan = sample_plan(&root);
        let resolved_from_file = SecretValue::Reference {
            reference: SecretRef {
                backend: "file".into(),
                key: file.display().to_string(),
            },
        };
        if field == "admin.password" {
            plan.admin.password = resolved_from_file;
        } else {
            plan.database.url = resolved_from_file;
        }

        let ports = TestPorts::default();
        let error = execute_install_apply(&ports, plan, InstallApplyOptions::default())
            .await
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains(code), "{field}: {message}");
        assert!(message.contains(field), "{field}: {message}");
        assert!(
            !message.contains(value),
            "{field}: secret value was exposed"
        );
        assert!(!error.requires_recovery(), "{field}");
        assert!(!ports.database_prepared.load(Ordering::Relaxed), "{field}");
        assert!(!root.exists(), "{field}");
        cleanup_temp_dir(&temp);
    }
}

#[tokio::test]
async fn another_install_preparation_cannot_create_layout_or_database() {
    let temp = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&temp).unwrap();
    let ports = TestPorts {
        mismatched_preparation: true,
        ..Default::default()
    };
    let root = temp.join("instance");
    let mut plan = sample_plan(&root);
    let composition = plan.topology.composition.take().unwrap();
    let mut distribution = plan.topology.distribution.take().unwrap();
    distribution.roles = vec![rustok_modules::ModuleStaticDistributionRoleArtifact {
        role: rustok_modules::ModuleStaticDistributionRole::Monolith,
        artifact_digest: format!("sha256:{}", "1".repeat(64)),
    }];
    distribution.role_set_digest =
        rustok_modules::ModuleStaticDistributionBuildEvidence::role_set_digest(&distribution.roles)
            .unwrap();
    plan.topology = InstallTopology::for_mode(InstallTopologyMode::Monolith)
        .bind_composition(composition.revision, composition.hash)
        .bind_distribution(distribution);

    let error = execute_install_apply(&ports, plan, InstallApplyOptions::default())
        .await
        .unwrap_err();

    assert!(error.to_string().contains("different install request"));
    assert!(!error.requires_recovery());
    assert!(ports.preparation_verified.load(Ordering::Relaxed));
    assert!(!ports.database_prepared.load(Ordering::Relaxed));
    assert!(!root.exists());
    assert!(ports.receipts.lock().unwrap().is_empty());
    cleanup_temp_dir(&temp);
}

#[tokio::test]
async fn changed_runtime_target_cannot_reach_owner_migrations() {
    let temp = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&temp).unwrap();
    let ports = TestPorts {
        mismatched_runtime_target: true,
        ..Default::default()
    };
    let error = execute_install_apply(&ports, sample_plan(&temp), InstallApplyOptions::default())
        .await
        .expect_err("preflight evidence cannot authorize a different runtime target");
    assert!(
        error
            .to_string()
            .contains("prepared database identity changed")
    );
    assert!(ports.database_prepared.load(Ordering::Relaxed));
    assert!(!ports.owner_schema_applied.load(Ordering::Relaxed));
    assert!(ports.receipts.lock().unwrap().is_empty());
    cleanup_temp_dir(&temp);
}

#[tokio::test]
async fn test_base_bundle_install_happy_path_and_candidate_role_prestaging() {
    let temp = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&temp).unwrap();

    let ports = TestPorts::default();
    let plan = sample_plan(&temp);
    let session_id = Uuid::new_v4();
    let options = InstallApplyOptions {
        session_id: Some(session_id),
        ..Default::default()
    };

    let output = execute_install_apply(&ports, plan, options)
        .await
        .expect("First-install apply must succeed");

    assert_eq!(output.status, "completed");
    assert_eq!(output.session_id, session_id);
    assert_eq!(output.tenant_id, Some(Uuid::from_u128(200)));

    // Verify candidate role deployment and health observations
    assert_eq!(output.deployment_receipt.deployment.observations.len(), 4);
    for obs in &output.deployment_receipt.deployment.observations {
        assert!(
            obs.health_evidence_reference
                .starts_with("probe://healthy/")
        );
    }

    // Verify step progression
    let states = ports.states.lock().unwrap().clone();
    assert_eq!(
        states,
        vec![
            InstallState::PreflightPassed,
            InstallState::ConfigPrepared,
            InstallState::DatabaseReady,
            InstallState::SchemaApplied,
            InstallState::SeedApplied,
            InstallState::AdminProvisioned,
            InstallState::Deploying,
            InstallState::Verified,
            InstallState::Completed,
        ]
    );

    // Verify receipts were durably recorded
    let receipts = ports.receipts.lock().unwrap().clone();
    assert!(output.demo_receipt_id.is_none());
    assert_eq!(receipts.len(), 9); // Preflight, Config, Database, Migrate, Seed, Admin, Deploy, Verify, Finalize
    assert_eq!(receipts[0].step, InstallStep::Preflight);
    assert_eq!(
        receipts[0].diagnostics["distribution_preparation"]["recovery_point_reference"],
        "controller:recovery-point"
    );

    cleanup_temp_dir(&temp);
}

#[tokio::test]
async fn demo_import_is_explicit_and_runs_after_verified_identity() {
    let temp = std::env::temp_dir().join(format!("rustok-demo-install-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&temp).unwrap();
    let ports = TestPorts::default();
    let mut plan = sample_plan(&temp);
    plan.import_demo_data = true;
    assert_eq!(
        plan.environment,
        rustok_installer::InstallEnvironment::Production
    );
    assert_eq!(plan.seed_profile, rustok_installer::SeedProfile::Minimal);
    let output = execute_install_apply(&ports, plan, InstallApplyOptions::default())
        .await
        .expect("demo install");
    assert!(output.demo_receipt_id.is_some());
    let receipts = ports.receipts.lock().unwrap();
    let verify = receipts
        .iter()
        .position(|receipt| receipt.step == InstallStep::Verify)
        .unwrap();
    let demo = receipts
        .iter()
        .position(|receipt| receipt.step == InstallStep::Demo)
        .unwrap();
    let finalize = receipts
        .iter()
        .position(|receipt| receipt.step == InstallStep::Finalize)
        .unwrap();
    assert!(verify < demo && demo < finalize);
    assert_eq!(
        receipts[demo].diagnostics["eligible_modules"],
        serde_json::json!(["content"])
    );
    drop(receipts);
    cleanup_temp_dir(&temp);
}

#[tokio::test]
async fn bootstrap_failure_after_owner_schema_requires_recovery() {
    let temp = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&temp).unwrap();

    let ports = TestPorts::default();
    *ports.fail_at_bootstrap.lock().unwrap() = true;

    let plan = sample_plan(&temp);
    let options = InstallApplyOptions::default();

    let err = execute_install_apply(&ports, plan, options)
        .await
        .unwrap_err();

    assert!(
        err.to_string()
            .contains("simulated bootstrap import failure")
    );

    // Base-distribution import follows owner schema creation. A failure here
    // must not claim that an already-mutated target was cleaned up.
    assert!(ports.database_prepared.load(Ordering::Relaxed));
    assert!(err.requires_recovery());
    assert_eq!(
        *ports.states.lock().unwrap(),
        [InstallState::RecoveryRequired]
    );
    assert!(ports.receipts.lock().unwrap().is_empty());

    cleanup_temp_dir(&temp);
}

#[tokio::test]
async fn signed_bootstrap_authority_and_exact_owner_evidence_are_mandatory() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use chrono::{Duration, Utc};
    use ed25519_dalek::{Signer, SigningKey};
    use rustok_modules::{
        MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT,
        ModuleStaticDistributionBootstrapPreparation, ModuleStaticDistributionBootstrapReceipt,
        ModuleStaticDistributionBootstrapReceiptPayload, ModuleStaticDistributionBuildEvidence,
        ModuleStaticDistributionReleaseAdmission, module_static_distribution_composition_digest,
    };
    use sha2::{Digest, Sha256};
    let digest = |c: char| format!("sha256:{}", c.to_string().repeat(64));
    let signer = SigningKey::from_bytes(&[7; 32]);
    let key = STANDARD.encode(signer.verifying_key().to_bytes());
    for failure in 0..9 {
        let now = Utc::now();
        let root = std::env::temp_dir().join(format!("rustok-invalid-signed-{}", Uuid::new_v4()));
        let ports = TestPorts {
            provide_signed_import: failure >= 4,
            provide_signed_readback: failure >= 5,
            mismatch_readback_at: if failure == 5 { 2 } else { 0 },
            await_bootstrap_expiry: failure == 7,
            await_bootstrap_expiry_at_confirmation: failure == 8,
            ..TestPorts::default()
        };
        let mut plan = sample_plan(&root);
        let composition = plan.topology.composition.clone().unwrap();
        let binding = plan.topology.distribution.as_mut().unwrap();
        let platform_source_digest = digest('1');
        let platform_source_reference = format!("cas://{platform_source_digest}");
        let toolchain_digest = digest('3');
        let build_target = "x86_64-unknown-linux-gnu".to_owned();
        let items = Vec::new();
        let payload = ModuleStaticDistributionBootstrapReceiptPayload {
            contract: MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT.into(),
            preparation_id: binding.preparation_id,
            distribution_release_id: binding.distribution_release_id,
            host_composition_revision: composition.revision,
            host_composition_hash: composition.hash,
            preparation: ModuleStaticDistributionBootstrapPreparation {
                composition_revision: 1,
                composition_digest: module_static_distribution_composition_digest(
                    &platform_source_reference,
                    &platform_source_digest,
                    &toolchain_digest,
                    &build_target,
                    &items,
                )
                .unwrap(),
                platform_source_reference,
                platform_source_digest,
                toolchain_digest,
                build_target,
                items,
                evidence: ModuleStaticDistributionBuildEvidence {
                    bundle_reference: binding.bundle_reference.clone(),
                    bundle_root_digest: binding.bundle_root_digest.clone(),
                    role_set_digest: binding.role_set_digest.clone(),
                    roles: binding.roles.clone(),
                    sbom_reference: "oci://base/sbom".into(),
                    sbom_digest: digest('4'),
                    provenance_reference: "oci://base/provenance".into(),
                    provenance_digest: digest('5'),
                    signature_reference: "oci://base/signature".into(),
                    signature_digest: digest('6'),
                    test_evidence_reference: "oci://base/tests".into(),
                    test_evidence_digest: digest('7'),
                },
                admission: ModuleStaticDistributionReleaseAdmission {
                    verifier_identity: "fixture-signer".into(),
                    policy_revision: "fixture-policy".into(),
                    evidence_reference: "oci://base/admission".into(),
                    evidence_digest: digest('8'),
                    signature_verified: true,
                    provenance_verified: true,
                    sbom_verified: true,
                    test_evidence_verified: true,
                    dependency_policy_verified: true,
                },
            },
            migration_plan_digest: digest('d'),
            data_contract_digest: digest('e'),
            signer_key_digest: format!(
                "sha256:{}",
                hex::encode(Sha256::digest(signer.verifying_key().to_bytes()))
            ),
            issued_at: now - Duration::hours(2),
            expires_at: match failure {
                2 => now - Duration::hours(1),
                7 | 8 => now + Duration::seconds(3),
                _ => now + Duration::hours(1),
            },
        };
        let signature = STANDARD.encode(
            signer
                .sign(&rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap())
                .to_bytes(),
        );
        let mut receipt = ModuleStaticDistributionBootstrapReceipt { payload, signature };
        if failure != 2 {
            receipt.verify(&key, now).unwrap();
        }
        if failure == 1 {
            receipt.payload.data_contract_digest = digest('f');
        }
        binding.bootstrap_receipt = Some(Box::new(receipt));
        let result = execute_install_apply(
            &ports,
            plan,
            InstallApplyOptions {
                bootstrap_public_key_base64: (failure != 0).then(|| key.clone()),
                ..InstallApplyOptions::default()
            },
        )
        .await;
        if failure == 6 {
            result.expect("exact signed import and both matching owner readbacks must converge");
            assert_eq!(ports.readbacks.load(Ordering::Relaxed), 2);
            let receipts = ports.receipts.lock().unwrap();
            let preflight = receipts
                .iter()
                .find(|receipt| receipt.step == InstallStep::Preflight)
                .unwrap();
            assert_eq!(
                preflight.diagnostics["base_distribution_binding"]["distribution_release_id"],
                Uuid::from_u128(2).to_string()
            );
            assert!(
                receipts
                    .iter()
                    .any(|receipt| receipt.step == InstallStep::Deploy)
            );
            drop(receipts);
            cleanup_temp_dir(&root);
            continue;
        }
        let error = result.unwrap_err();
        if failure < 3 || failure == 7 {
            assert!(
                error.to_string().contains("signed base distribution"),
                "{error}"
            );
            assert!(!error.requires_recovery());
            assert_eq!(
                ports.preparation_verified.load(Ordering::Relaxed),
                failure == 7
            );
            assert!(!ports.database_prepared.load(Ordering::Relaxed));
            assert!(!root.exists());
        } else if failure == 8 {
            assert!(
                error.to_string().contains("signed base distribution"),
                "{error}"
            );
            assert!(error.requires_recovery());
            assert!(ports.preparation_verified.load(Ordering::Relaxed));
            assert!(ports.database_prepared.load(Ordering::Relaxed));
            assert!(root.exists());
            assert!(!ports.owner_schema_applied.load(Ordering::Relaxed));
            assert!(!ports.remaining_schema_applied.load(Ordering::Relaxed));
            assert!(ports.states.lock().unwrap().is_empty());
            assert!(ports.receipts.lock().unwrap().is_empty());
            assert_eq!(ports.readbacks.load(Ordering::Relaxed), 0);
        } else {
            assert!(error.requires_recovery(), "case {failure}: {error}");
            assert_eq!(
                ports.states.lock().unwrap().last(),
                Some(&InstallState::RecoveryRequired)
            );
            assert!(
                !ports
                    .receipts
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|receipt| receipt.step == InstallStep::Deploy)
            );
            match failure {
                3 => {
                    assert!(
                        error.to_string().contains("no import acknowledgement"),
                        "{error}"
                    );
                    assert!(!ports.remaining_schema_applied.load(Ordering::Relaxed));
                    assert_eq!(ports.readbacks.load(Ordering::Relaxed), 0);
                }
                4 => {
                    assert!(
                        error.to_string().contains("current owner binding"),
                        "{error}"
                    );
                    assert_eq!(ports.readbacks.load(Ordering::Relaxed), 1);
                    assert!(ports.receipts.lock().unwrap().is_empty());
                }
                5 => {
                    assert!(
                        error.to_string().contains("current owner binding"),
                        "{error}"
                    );
                    assert_eq!(ports.readbacks.load(Ordering::Relaxed), 2);
                    assert!(
                        ports
                            .states
                            .lock()
                            .unwrap()
                            .contains(&InstallState::AdminProvisioned)
                    );
                }
                _ => unreachable!(),
            }
            cleanup_temp_dir(&root);
        }
    }
}

#[tokio::test]
async fn owner_readback_refusal_prevents_seed_or_rollout_and_requires_recovery() {
    for fail_at_readback in [1, 2] {
        let temp = std::env::temp_dir().join(format!("rustok-readback-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp).unwrap();
        let ports = TestPorts {
            fail_at_readback,
            ..TestPorts::default()
        };
        let error =
            execute_install_apply(&ports, sample_plan(&temp), InstallApplyOptions::default())
                .await
                .unwrap_err();
        assert!(error.requires_recovery());
        assert!(
            error
                .to_string()
                .contains("simulated owner readback refusal")
        );
        assert_eq!(ports.readbacks.load(Ordering::Relaxed), fail_at_readback);
        let states = ports.states.lock().unwrap();
        assert_eq!(states.last(), Some(&InstallState::RecoveryRequired));
        let receipts = ports.receipts.lock().unwrap();
        assert!(
            !receipts
                .iter()
                .any(|receipt| receipt.step == InstallStep::Deploy)
        );
        if fail_at_readback == 1 {
            assert!(
                receipts.is_empty(),
                "preflight must not succeed before actual readback"
            );
            assert!(!states.contains(&InstallState::SeedApplied));
        } else {
            assert!(states.contains(&InstallState::AdminProvisioned));
            assert!(!states.contains(&InstallState::Verified));
        }
        drop(receipts);
        drop(states);
        cleanup_temp_dir(&temp);
    }
}

#[tokio::test]
async fn test_recovery_required_on_post_schema_seed_failure() {
    let temp = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&temp).unwrap();

    let ports = TestPorts::default();
    *ports.fail_at_seed.lock().unwrap() = true;

    let plan = sample_plan(&temp);
    let options = InstallApplyOptions::default();

    let err = execute_install_apply(&ports, plan, options)
        .await
        .unwrap_err();

    assert!(err.to_string().contains("simulated seed error"));

    // Verify that after SchemaApplied, failure marks RecoveryRequired
    let states = ports.states.lock().unwrap().clone();
    assert_eq!(
        states,
        vec![
            InstallState::PreflightPassed,
            InstallState::ConfigPrepared,
            InstallState::DatabaseReady,
            InstallState::SchemaApplied,
            InstallState::RecoveryRequired,
        ]
    );

    cleanup_temp_dir(&temp);
}

#[tokio::test]
async fn verification_with_different_identities_never_finalizes_installation() {
    for verified in [
        (Uuid::from_u128(201), Uuid::from_u128(300)),
        (Uuid::from_u128(200), Uuid::from_u128(301)),
    ] {
        let temp = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp).unwrap();
        let ports = TestPorts::default();
        *ports.verified_ids.lock().unwrap() = Some(verified);

        let error =
            execute_install_apply(&ports, sample_plan(&temp), InstallApplyOptions::default())
                .await
                .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("different tenant or administrator identity")
        );
        let states = ports.states.lock().unwrap();
        assert_eq!(states.last(), Some(&InstallState::RecoveryRequired));
        assert!(!states.contains(&InstallState::Verified));
        cleanup_temp_dir(&temp);
    }
}

#[tokio::test]
async fn module_selection_mismatch_cannot_write_a_successful_verify_receipt() {
    for (observed, expected_message) in [
        (
            vec!["content"],
            "expected enabled but unavailable: commerce",
        ),
        (
            vec!["content", "commerce", "forum"],
            "expected disabled but enabled: forum",
        ),
    ] {
        let temp = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp).unwrap();
        let ports = TestPorts::default();
        *ports.verified_modules.lock().unwrap() =
            Some(observed.into_iter().map(str::to_owned).collect());
        let mut plan = sample_plan(&temp);
        plan.modules.disable.push("forum".into());
        let error = execute_install_apply(&ports, plan, InstallApplyOptions::default())
            .await
            .unwrap_err();

        assert!(error.to_string().contains(expected_message), "{error}");
        let states = ports.states.lock().unwrap();
        assert_eq!(states.last(), Some(&InstallState::RecoveryRequired));
        assert!(!states.contains(&InstallState::Verified));
        assert!(!states.contains(&InstallState::Completed));
        assert!(
            !ports
                .receipts
                .lock()
                .unwrap()
                .iter()
                .any(|receipt| receipt.step == InstallStep::Verify)
        );
        cleanup_temp_dir(&temp);
    }
}

#[tokio::test]
async fn module_selection_allows_extra_modules_outside_the_seed_selection() {
    let temp = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&temp).unwrap();
    let ports = TestPorts::default();
    *ports.verified_modules.lock().unwrap() =
        Some(vec!["content".into(), "commerce".into(), "channel".into()]);
    let mut plan = sample_plan(&temp);
    plan.modules.disable.push("forum".into());
    let output = execute_install_apply(&ports, plan, InstallApplyOptions::default())
        .await
        .expect("unrelated modules are not required to be disabled");
    assert_eq!(output.status, "completed");
    cleanup_temp_dir(&temp);
}

#[tokio::test]
async fn test_recovery_required_on_deployment_rollout_failure() {
    let temp = std::env::temp_dir().join(format!("rustok-install-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&temp).unwrap();

    let ports = TestPorts::default();
    *ports.fail_at_deployment.lock().unwrap() = true;

    let plan = sample_plan(&temp);
    let options = InstallApplyOptions::default();

    let err = execute_install_apply(&ports, plan, options)
        .await
        .unwrap_err();

    assert!(
        err.to_string()
            .contains("simulated deployment rollout failure")
    );

    let states = ports.states.lock().unwrap().clone();
    assert_eq!(
        states,
        vec![
            InstallState::PreflightPassed,
            InstallState::ConfigPrepared,
            InstallState::DatabaseReady,
            InstallState::SchemaApplied,
            InstallState::SeedApplied,
            InstallState::AdminProvisioned,
            InstallState::Deploying,
            InstallState::RecoveryRequired,
        ]
    );

    cleanup_temp_dir(&temp);
}
