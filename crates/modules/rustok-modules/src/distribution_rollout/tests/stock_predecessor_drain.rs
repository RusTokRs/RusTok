//! Real predecessor process and signed maintenance, with owner-prepared
//! assignment and a fresh backup, on the disposable native rollout fixture.
use super::*;
use crate::{ModuleStaticNativeDrainPlan, ModuleStaticNativePredecessorDrainReceipt};
use std::io::Read;
use uuid::Uuid;

pub(in super::super) fn predecessor_binary() -> Option<PathBuf> {
    std::env::var_os("RUSTOK_NATIVE_STOCK_PREDECESSOR_BINARY")
        .map(|path| std::fs::canonicalize(path).unwrap())
}

pub(in super::super) fn file_digest(path: &Path) -> String {
    let mut file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    let mut hash = Sha256::new();
    let mut buf = [0_u8; 65536];
    loop {
        let length = file.read(&mut buf).unwrap();
        if length == 0 {
            break;
        }
        hash.update(&buf[..length]);
    }
    format!("sha256:{}", hex::encode(hash.finalize()))
}

pub(in super::super) async fn run_real_predecessor_drain(
    db: &DatabaseConnection,
    successor: &SuccessorBootFixture,
    predecessor: &Path,
    plan: &ModuleStaticNativeDrainPlan,
    operator: &ModuleCommandContext,
) -> Option<ModuleStaticNativePredecessorDrainReceipt> {
    use rustok_runtime::{InstanceLayout, InstancePlacement, RoleMaterializationRequest};
    let scratch = tempfile::tempdir().unwrap();
    let placement = InstancePlacement::new(scratch.path().join("instance").display().to_string());
    let layout = InstanceLayout::resolve(placement, scratch.path()).unwrap();
    rustok_runtime::prepare_instance_layout(&layout).unwrap();
    assert!(successor.endpoint.path().starts_with("/native_boot_test_"));
    let row = db.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT c.system_identifier::text, d.oid::bigint AS database_oid, d.datname::text AS database_name,
            pg_catalog.host(pg_catalog.inet_server_addr()) AS server_address, pg_catalog.inet_server_port() AS server_port
         FROM pg_catalog.pg_control_system() AS c
         JOIN pg_catalog.pg_database AS d ON d.datname = pg_catalog.current_database()",
    )).await.unwrap().unwrap();
    let target = json!({
        "system_identifier": row.try_get::<String>("", "system_identifier").unwrap(),
        "database_oid": row.try_get::<i64>("", "database_oid").unwrap(),
        "database_name": row.try_get::<String>("", "database_name").unwrap(),
        "server_address": row.try_get::<String>("", "server_address").unwrap(),
        "server_port": row.try_get::<i32>("", "server_port").unwrap(),
    });
    let [old] = plan.predecessor.assignments.as_slice() else {
        panic!("expected old monolith")
    };
    let [next] = plan.candidate.assignments.as_slice() else {
        panic!("expected new monolith")
    };
    assert_eq!(old.node_id, next.node_id);
    assert_ne!(
        old.candidate_artifact_digest,
        next.candidate_artifact_digest
    );
    let operations = Uuid::new_v4();
    let host = StockActivation::start_controller(
        db,
        successor,
        layout.root(),
        operations,
        json!({
            "payload": {
                "placement": layout.placement(), "target": target, "node_id": old.node_id,
                "operations_release_id": operations,
            }
        }),
        true,
    )
    .await
    .unwrap();
    for (path, digest) in [
        (predecessor, &old.candidate_artifact_digest),
        (successor.binary.as_path(), &next.candidate_artifact_digest),
    ] {
        let staged = layout.deployment_cache_entry(digest).unwrap();
        std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
        std::fs::copy(path, staged).unwrap();
    }
    let request = RoleMaterializationRequest {
        operation_id: plan.predecessor.rollout_id,
        role: "monolith".into(),
        bundle_digest: plan.predecessor.bundle_root_digest.clone(),
        artifact_digest: old.candidate_artifact_digest.clone(),
    };
    rustok_runtime::materialize_role(&layout, request.clone()).unwrap();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let ready = host.target.join("old-pid.json");
    let receipt = host.target.join("old-stop.json");
    let shutdown = host.target.join("predecessor-test-shutdown");
    let config = host.target.join("drain-agent.json");
    std::fs::write(
        &config,
        json!({
            "role": request, "port": port, "ready": ready, "receipt": receipt, "shutdown": shutdown,
            "environment": {
                "DATABASE_URL": successor.endpoint.as_str(), "RUSTOK_ENV": "browser-smoke",
                "RUSTOK_CONFIG_DIR": successor.config.path(),
                "RUSTOK_JWT_KEYRING_FILE": successor.config.path().join("jwt.json"),
                "RUSTOK_MODULES_MANIFEST": &successor.manifest,
            }
        })
        .to_string(),
    )
    .unwrap();
    let agent = std::env::var_os("RUSTOK_NATIVE_STOCK_PAUSED_AGENT_TEST").unwrap();
    let mut supervisor_command = Command::new(std::fs::canonicalize(agent).unwrap());
    supervisor_command
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "native_main::tests::stock_predecessor_drain_subprocess",
        ])
        .env_clear()
        .env("RUSTOK_STOCK_AGENT_TEST_CONFIG", config)
        .env("RUSTOK_INSTANCE_ROOT", layout.root())
        .env("RUSTOK_ARTIFACT_NODE_AGENT_NODE_ID", &old.node_id)
        .env(
            "RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_ENDPOINT",
            &host.controller_endpoint,
        )
        .env(
            "RUSTOK_ARTIFACT_NODE_AGENT_DRAIN_CONTROLLER_CLIENT_CERT_PEM",
            host.tls.join("drainer.crt"),
        )
        .env(
            "RUSTOK_ARTIFACT_NODE_AGENT_DRAIN_CONTROLLER_CLIENT_KEY_PEM",
            host.tls.join("drainer.key"),
        )
        .env(
            "RUSTOK_ARTIFACT_NODE_AGENT_DRAIN_CONTROLLER_SERVER_CA_PEM",
            host.tls.join("ca.crt"),
        )
        .env(
            "RUSTOK_ARTIFACT_NODE_AGENT_DRAIN_CONTROLLER_SERVER_DOMAIN",
            "localhost",
        )
        .kill_on_drop(true);
    let supervisor = successor
        .database
        .spawn_child_with_completion_contract(&mut supervisor_command)
        .unwrap();
    let pid: u32 = tokio::time::timeout(Duration::from_secs(22), async {
        loop {
            assert!(
                supervisor.try_wait().await.unwrap().is_none(),
                "predecessor fixture exited early"
            );
            if let Ok(bytes) = std::fs::read(&ready) {
                break serde_json::from_slice(&bytes).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap();
    let url = format!("http://127.0.0.1:{port}/health/ready");
    assert!(client.get(&url).send().await.unwrap().status().is_success());
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert!(!receipt.exists());
    assert!(client.get(&url).send().await.unwrap().status().is_success());

    release_migration::record_predecessor_baseline(successor, port, &old.candidate_artifact_digest)
        .await;
    release_migration::register_predecessor_account(db, successor, port).await;

    let backup = successor.config.path().join("predecessor.dump");
    let dump = std::env::var_os("RUSTOK_NATIVE_STOCK_TEST_PG_DUMP").unwrap();
    let mut dump_command = Command::new(dump);
    dump_command
        .env_clear()
        .args(["--format=custom", "--dbname", successor.endpoint.as_str()])
        .arg("--file")
        .arg(&backup)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let dump = successor.database.spawn_child(&mut dump_command).unwrap();
    let output = tokio::time::timeout(
        Duration::from_secs(180),
        dump.wait_with_output_bounded(1024 * 1024),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        output.status.success(),
        "fixture backup: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let hash = file_digest(&backup);
    let config = host.target.join("maintenance.json");
    let signer = SigningKey::from_bytes(&[87; 32]);
    let rollback_signer = SigningKey::from_bytes(&[88; 32]);
    let (test_target, expanded_journal_digest, read_write_evidence_digest, compatible) =
        release_migration::rehearse_before_maintenance(
            db,
            successor,
            successor
                .update_rehearsal
                .as_ref()
                .expect("owned update_rehearsal"),
            predecessor,
            &backup,
        )
        .await;
    let source_journal = release_migration::migration_journal(db).await;
    let release_before = load_release_state(db, false).await.unwrap();
    let rollout_before = load_rollout_state(db, false).await.unwrap();
    let checked_at = Utc::now();
    let rehearsal_payload = json!({
        "contract": "rustok.core_update_rollback_rehearsal",
        "rollout_id": plan.candidate.rollout_id,
        "predecessor_rollout_id": plan.predecessor.rollout_id,
        "expected_plan_digest": plan.plan_digest,
        "candidate_artifact_digest": next.candidate_artifact_digest,
        "predecessor_artifact_digest": old.candidate_artifact_digest,
        "deployment_target": target,
        "rehearsal_target": test_target,
        "source_backup_digest": hash,
        "expanded_journal_digest": expanded_journal_digest,
        "read_write_evidence_digest": read_write_evidence_digest,
        "checked_at": checked_at,
        "valid_until": checked_at + chrono::Duration::minutes(5),
        "outcome": if compatible { "compatible" } else { "incompatible" },
        "signer_key_digest": digest(rollback_signer.verifying_key().as_bytes()),
    });
    let rehearsal_digest =
        digest(&rustok_api::manifest_hash::canonical_json_bytes(&rehearsal_payload).unwrap());
    let rehearsal = signed(rehearsal_payload, &rollback_signer);
    let mut context = operator.clone();
    context.idempotency_key = Uuid::new_v4();
    let now = Utc::now();
    let approval = signed(
        json!({
            "contract": "rustok.core_update_maintenance",
            "rollout_id": plan.candidate.rollout_id, "predecessor_rollout_id": plan.predecessor.rollout_id,
            "node_id": old.node_id, "expected_plan_digest": plan.plan_digest,
            "candidate_artifact_digest": next.candidate_artifact_digest,
            "predecessor_artifact_digest": old.candidate_artifact_digest,
            "placement": layout.placement(), "target": target, "operations_release_id": operations,
            "recovery_backup_digest": hash, "recovery_evidence_digest": hash,
            "rollback_rehearsal_digest": rehearsal_digest,
            "signer_key_digest": digest(signer.verifying_key().as_bytes()),
            "issued_at": now, "expires_at": now + chrono::Duration::seconds(25),
            "context": context,
        }),
        &signer,
    );
    std::fs::write(
        &config,
        json!({
            "controller_endpoint": host.controller_endpoint,
            "maintenance": approval, "tools": host.tools, "recovery_backup": backup,
            "rollback_rehearsal": rehearsal,
        })
        .to_string(),
    )
    .unwrap();
    let mut cli = host.cli_command("update-maintenance");
    cli.env("RUSTOK_INSTALL_UPDATE_MAINTENANCE_CONFIG", config)
        .env(
            "RUSTOK_INSTALL_ROLLBACK_REHEARSAL_PUBLIC_KEY",
            public_key(&rollback_signer),
        )
        .env(
            "RUSTOK_INSTALL_MAINTENANCE_SUPERVISOR_PUBLIC_KEY",
            public_key(&signer),
        );
    let output = tokio::time::timeout(Duration::from_secs(12), cli.output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(compatible, !with_version_migration());
    if !compatible {
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("no stop authorized"));
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT EXISTS(SELECT 1 FROM module_static_native_drain_authorizations
                           WHERE rollout_id = $1) AS authorized",
                [plan.candidate.rollout_id.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert!(!row.try_get::<bool>("", "authorized").unwrap());
        assert!(!receipt.exists());
        assert!(client.get(&url).send().await.unwrap().status().is_success());
        assert!(supervisor.try_wait().await.unwrap().is_none());
        release_migration::verify_source_after_denied_update(successor, port).await;
        assert_eq!(
            release_migration::migration_journal(db).await,
            source_journal
        );
        assert_eq!(load_release_state(db, false).await.unwrap(), release_before);
        assert_eq!(load_rollout_state(db, false).await.unwrap(), rollout_before);
        assert!(!receipt.exists());
        assert!(supervisor.try_wait().await.unwrap().is_none());
        std::fs::write(&shutdown, b"fixture cleanup").unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(17), supervisor.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        assert!(!receipt.exists());
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
        supervisor.confirm_descendant_completion().await.unwrap();
        emit_stock_evidence(format_args!(
            "PASS: incompatible predecessor rejected before maintenance authorization; serving account read/write, owner heads and source journal preserved"
        ));
        host.stop_controller().await;
        return None;
    }
    assert!(
        output.status.success(),
        "maintenance CLI: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(18), supervisor.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    let stopped: ModuleStaticNativePredecessorDrainReceipt =
        serde_json::from_slice(&std::fs::read(receipt).unwrap()).unwrap();
    assert_eq!(stopped.predecessor_rollout_id, plan.predecessor.rollout_id);
    let row = db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT predecessor_pid FROM module_static_native_predecessor_drains WHERE rollout_id = $1",
        [plan.candidate.rollout_id.into()],
    )).await.unwrap().unwrap();
    assert_eq!(
        row.try_get::<i64>("", "predecessor_pid").unwrap(),
        i64::from(pid)
    );
    supervisor.confirm_descendant_completion().await.unwrap();
    host.stop_controller().await;
    Some(stopped)
}

/// Full stock CLI verification of the grant, while the real incumbent and
/// proxy keep serving. Preparation is driven by the fixture's owner/agent
/// ports; there is deliberately no Recovery stop consumer in this test.
pub(super) async fn verify_recovery_cli(
    host: &StockActivation,
    db: &DatabaseConnection,
    fixture: &SuccessorBootFixture,
    proof: &SignedSuccessorBootFixture,
    operator: &ModuleCommandContext,
    predecessor: &Path,
    (incumbent_id, incumbent_pid, incumbent_port): (Uuid, u32, u16),
) {
    use super::super::{CapturingEventWriter, FixedStageTopology, TestNativeMaintenanceGate};
    use crate::{
        ControlPlaneInfrastructure, ModuleControlPlane, ModuleStaticDistributionAgentPort,
        ModuleStaticDistributionAssignment, ModuleStaticDistributionAssignmentClaimCommand,
        ModuleStaticDistributionAssignmentReport, ModuleStaticDistributionRecoveryRequest,
        ModuleStaticDistributionTopologySnapshot,
    };
    use std::sync::Arc;

    let incumbent = load_rollout(db, incumbent_id, false).await.unwrap();
    let retained = load_rollout(db, incumbent.predecessor_rollout_id.unwrap(), false)
        .await
        .unwrap();
    let artifact = &retained.assignments[0].candidate_artifact_digest;
    assert_eq!(file_digest(predecessor), *artifact);
    let cache = proof.layout.deployment_cache_entry(artifact).unwrap();
    std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
    std::fs::copy(predecessor, cache).unwrap();

    // Fresh archive from the updated primary, not the pre-update archive.
    let backup = host.target.join("recovery-source.dump");
    let mut dump_command =
        Command::new(std::env::var_os("RUSTOK_NATIVE_STOCK_TEST_PG_DUMP").unwrap());
    dump_command
        .env_clear()
        .args(["--format=custom", "--dbname", fixture.endpoint.as_str()])
        .arg("--file")
        .arg(&backup)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let dump = fixture.database.spawn_child(&mut dump_command).unwrap();
    let output = tokio::time::timeout(
        Duration::from_secs(180),
        dump.wait_with_output_bounded(1024 * 1024),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        output.status.success(),
        "recovery backup: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let backup_digest = file_digest(&backup);
    let (test_target, journal_digest, read_write_digest, compatible) =
        release_migration::rehearse_before_maintenance(
            db,
            fixture,
            fixture
                .recovery_rehearsal
                .as_ref()
                .expect("owned recovery_rehearsal"),
            predecessor,
            &backup,
        )
        .await;
    assert!(compatible);

    let state = load_rollout_state(db, false).await.unwrap();
    let release = load_release_state(db, false).await.unwrap();
    assert_eq!(state.converged_id(), Some(incumbent_id));
    let infrastructure = ControlPlaneInfrastructure::default()
        .with_transactional_event_writer(Arc::new(CapturingEventWriter::default()));
    let owner = ModuleControlPlane::with_infrastructure(db.clone(), infrastructure.clone())
        .static_distribution_rollout(
            TestNativeMaintenanceGate,
            FixedStageTopology(ModuleStaticDistributionTopologySnapshot {
                topology_reference: retained.topology_reference.clone(),
                topology_digest: retained.topology_digest.clone(),
                assignments: retained
                    .assignments
                    .iter()
                    .map(|assignment| ModuleStaticDistributionAssignment {
                        node_id: assignment.node_id.clone(),
                        role: assignment.role,
                        candidate_artifact_digest: assignment.candidate_artifact_digest.clone(),
                    })
                    .collect(),
            }),
        );
    let node = &incumbent.assignments[0].node_id;
    let mut context = operator.clone();
    context.idempotency_key = Uuid::new_v4();
    let recovery = owner
        .recover(ModuleStaticDistributionRecoveryRequest {
            current_rollout_id: incumbent_id,
            expected_release_state_revision: release.revision,
            expected_rollout_state_revision: state.revision,
            policy_revision: incumbent.policy_revision.clone(),
            reason: "native serving continuity fixture".into(),
            context,
        })
        .await
        .unwrap();
    let agent = crate::distribution_rollout::agent::SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
        db.clone(), infrastructure,
    );
    let agent_id = "stock-recovery-cli-preparer".to_owned();
    let work = agent
        .claim_preparation(ModuleStaticDistributionAssignmentClaimCommand {
            node_id: node.clone(),
            agent_id: agent_id.clone(),
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(work.rollout.rollout_id, recovery.rollout_id);
    agent
        .report_assignment(ModuleStaticDistributionAssignmentReport {
            claim_id: work.claim_id,
            rollout_id: work.rollout.rollout_id,
            node_id: node.clone(),
            role: work.assignment.role,
            candidate_artifact_digest: artifact.clone(),
            expected_observation_revision: work.expected_observation_revision,
            phase: ModuleReconciliationPhase::Prepared,
            distribution_release_id: work.rollout.distribution_release_id,
            distribution_release_revision: work.rollout.distribution_release_revision,
            composition_revision: work.rollout.composition_revision,
            composition_digest: work.rollout.composition_digest,
            bundle_root_digest: work.rollout.bundle_root_digest,
            role_set_digest: work.rollout.role_set_digest,
            policy_revision: work.rollout.policy_revision,
            executor_mode: work.rollout.executor_mode,
            health_evidence: None,
            failure: None,
            agent_id,
            idempotency_key: Uuid::new_v4(),
        })
        .await
        .unwrap();

    let placement = &host.launch["payload"]["placement"];
    let target = &host.launch["payload"]["target"];
    let plan_config = host.target.join("recovery-plan.json");
    std::fs::write(
        &plan_config,
        json!({
            "controller_endpoint": host.controller_endpoint, "tools": host.tools,
            "recovery_backup": backup, "inspection": {
                "node_id": node, "placement": placement, "target": target,
                "operations_release_id": proof.operations_release_id,
                "candidate_artifact_digest": artifact, "recovery_backup_digest": backup_digest,
            },
        })
        .to_string(),
    )
    .unwrap();
    let plan: Value = cli_json(
        tokio::time::timeout(
            Duration::from_secs(12),
            host.cli_command("recovery-drain-plan")
                .env("RUSTOK_INSTALL_RECOVERY_DRAIN_CONFIG", &plan_config)
                .args(["--rollout-id", &recovery.rollout_id.to_string()])
                .output(),
        )
        .await
        .unwrap()
        .unwrap(),
    );
    assert_eq!(plan["predecessor_pid"], incumbent_pid);
    assert_eq!(plan["rollout_id"], json!(recovery.rollout_id));
    assert_eq!(plan["candidate_artifact_digest"], *artifact);
    let rollback_signer = SigningKey::from_bytes(&[99; 32]);
    let operator_signer = SigningKey::from_bytes(&[100; 32]);
    let config = host.target.join("recovery-maintenance.json");
    let checked_at = Utc::now();
    let mut context = operator.clone();
    context.idempotency_key = Uuid::new_v4();
    let write_config = |tested: &str, outcome: &str, reviewed_journal: &str| {
        let evidence_digest = if outcome == "compatible" {
            read_write_digest.clone()
        } else {
            digest(b"fixture negative Recovery rehearsal decision")
        };
        let rehearsed = json!({
            "contract": "rustok.core_recovery_target_rehearsal",
            "rollout_id": recovery.rollout_id, "predecessor_rollout_id": incumbent_id,
            "expected_plan_digest": plan["expected_plan_digest"],
            "predecessor_artifact_digest": plan["predecessor_artifact_digest"],
            "candidate_artifact_digest": artifact, "tested_artifact_digest": tested,
            "deployment_target": target, "rehearsal_target": test_target,
            "source_backup_digest": backup_digest, "expanded_journal_digest": reviewed_journal,
            "read_write_evidence_digest": evidence_digest, "outcome": outcome,
            "checked_at": checked_at, "valid_until": checked_at + chrono::Duration::minutes(2),
            "signer_key_digest": digest(rollback_signer.verifying_key().as_bytes()),
        });
        let rehearsal_digest =
            digest(&rustok_api::manifest_hash::canonical_json_bytes(&rehearsed).unwrap());
        let maintenance = json!({
            "contract": "rustok.core_recovery_maintenance",
            "rollout_id": recovery.rollout_id, "predecessor_rollout_id": incumbent_id,
            "node_id": node, "expected_plan_digest": plan["expected_plan_digest"],
            "predecessor_artifact_digest": plan["predecessor_artifact_digest"],
            "candidate_artifact_digest": artifact, "placement": placement,
            "target": target, "operations_release_id": proof.operations_release_id,
            "recovery_backup_digest": backup_digest, "recovery_evidence_digest": evidence_digest,
            "rollback_rehearsal_digest": rehearsal_digest,
            "signer_key_digest": digest(operator_signer.verifying_key().as_bytes()),
            "issued_at": checked_at, "expires_at": checked_at + chrono::Duration::seconds(35),
            "context": context,
        });
        std::fs::write(&config, json!({
            "controller_endpoint": host.controller_endpoint, "tools": host.tools, "recovery_backup": backup,
            "maintenance": signed(maintenance, &operator_signer), "rollback_rehearsal": signed(rehearsed, &rollback_signer),
        }).to_string()).unwrap();
    };
    let command = || {
        let mut cmd = host.cli_command("recovery-maintenance");
        cmd.env("RUSTOK_INSTALL_RECOVERY_MAINTENANCE_CONFIG", &config)
            .env(
                "RUSTOK_INSTALL_RECOVERY_SUPERVISOR_PUBLIC_KEY",
                public_key(&operator_signer),
            )
            .env(
                "RUSTOK_INSTALL_RECOVERY_REHEARSAL_PUBLIC_KEY",
                public_key(&rollback_signer),
            );
        cmd
    };
    write_config(
        plan["predecessor_artifact_digest"].as_str().unwrap(),
        "compatible",
        &journal_digest,
    );
    let refused = tokio::time::timeout(Duration::from_secs(12), command().output())
        .await
        .unwrap()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("rollback rehearsal"));
    let grant = || {
        Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT plan_digest, dispatch_key FROM module_static_native_drain_authorizations WHERE rollout_id = $1",
            [recovery.rollout_id.into()],
        )
    };
    assert!(db.query_one_raw(grant()).await.unwrap().is_none());
    let recovery_before = load_rollout_state(db, false).await.unwrap();
    let journal_before = release_migration::migration_journal(db).await;
    // Exercise refusal of a separately signed negative decision, even when
    // the exact retained image, plan and rehearsal target are otherwise valid.
    write_config(artifact, "incompatible", &journal_digest);
    let refused = tokio::time::timeout(Duration::from_secs(12), command().output())
        .await
        .unwrap()
        .unwrap();
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("no stop authorized"));
    assert!(db.query_one_raw(grant()).await.unwrap().is_none());
    assert_eq!(load_release_state(db, false).await.unwrap(), release);
    assert_eq!(
        load_rollout_state(db, false).await.unwrap(),
        recovery_before
    );
    assert_eq!(
        release_migration::migration_journal(db).await,
        journal_before
    );
    release_migration::verify_account(fixture, incumbent_port).await;
    emit_stock_evidence(format_args!(
        "PASS: exact signed incompatible Recovery decision refused without stop authorization or head/journal changes; incumbent still serves"
    ));
    // A positive signature over another journal is not permission to
    // stop the currently serving incumbent, even with the correct plan.
    let mismatched_journal = digest(b"fixture other migration journal");
    write_config(artifact, "compatible", &mismatched_journal);
    let refused = tokio::time::timeout(Duration::from_secs(12), command().output())
        .await
        .unwrap()
        .unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("migration journal"),
        "Recovery must refuse an otherwise valid approval for a different journal"
    );
    assert!(db.query_one_raw(grant()).await.unwrap().is_none());
    assert_eq!(load_release_state(db, false).await.unwrap(), release);
    assert_eq!(
        load_rollout_state(db, false).await.unwrap(),
        recovery_before
    );
    assert_eq!(
        release_migration::migration_journal(db).await,
        journal_before
    );
    release_migration::verify_account(fixture, incumbent_port).await;
    emit_stock_evidence(format_args!(
        "PASS: positive signed Recovery rehearsal for a different journal refused by the live owner before stop; incumbent still serves"
    ));
    write_config(artifact, "compatible", &journal_digest);
    let receipt: Value = cli_json(
        tokio::time::timeout(Duration::from_secs(12), command().output())
            .await
            .unwrap()
            .unwrap(),
    );
    assert_eq!(receipt["rollout_id"], json!(recovery.rollout_id));
    assert_eq!(
        receipt["expected_plan_digest"],
        plan["expected_plan_digest"]
    );
    if with_recovery_execution() {
        // The serving agent may already have consumed the grant. The fixture
        // verifies its exact clean-exit record instead of assuming no dispatch.
        return;
    }
    let replay: Value = cli_json(
        tokio::time::timeout(Duration::from_secs(12), command().output())
            .await
            .unwrap()
            .unwrap(),
    );
    assert_eq!(receipt, replay);
    let row = db.query_one_raw(grant()).await.unwrap().unwrap();
    assert_eq!(
        row.try_get::<String>("", "plan_digest").unwrap(),
        plan["expected_plan_digest"].as_str().unwrap()
    );
    assert!(
        row.try_get::<Option<Uuid>>("", "dispatch_key")
            .unwrap()
            .is_none()
    );
    assert_eq!(load_release_state(db, false).await.unwrap(), release);
    assert_eq!(
        load_rollout_state(db, false).await.unwrap().observed_id,
        Some(incumbent_id)
    );
    emit_stock_evidence(format_args!(
        "PASS: signed Recovery CLI grant accepted and replayed without dispatch; wrong retained artifact rejected"
    ));
    if std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_OWNER_DISPATCH").is_some() {
        use crate::ModuleStaticNativeDrainClaimCommand;
        use crate::distribution_rollout::{
            native_activation::load_native_activation, native_serving::load_serving_lease,
        };
        use sea_orm::TransactionTrait;

        let tx = db.begin().await.unwrap();
        let activation = load_native_activation(&tx, incumbent_id)
            .await
            .unwrap()
            .unwrap();
        let live = load_serving_lease(&tx, incumbent_id, activation.receipt.lease_key)
            .await
            .unwrap()
            .unwrap();
        tx.rollback().await.unwrap();
        let claim = ModuleStaticNativeDrainClaimCommand {
            predecessor_rollout_id: incumbent_id,
            dispatch_key: Uuid::new_v4(),
            node_id: node.clone(),
            actor_id: live.executor_id,
        };
        assert!(
            agent
                .claim_native_drain(claim.clone())
                .await
                .unwrap()
                .is_none()
        );

        // The stock fixture creates this disposable database itself. Change
        // only the timestamp of one existing row, leaving the migration names
        // unchanged, then restore the exact row before continuing the test.
        let journal = rustok_core::migrations::observe_postgres_migration_journal(db)
            .await
            .unwrap();
        let (version, timestamp) = journal.first().unwrap();
        let change_timestamp = |value| {
            Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE public.seaql_migrations SET applied_at = $1 WHERE version = $2",
                [value, version.clone().into()],
            )
        };
        let changed = || change_timestamp(timestamp.checked_add(1).unwrap().into());
        let restored = || change_timestamp((*timestamp).into());
        assert_eq!(db.execute_raw(changed()).await.unwrap().rows_affected(), 1);
        let refused = agent.claim_native_recovery_drain(claim.clone()).await;
        let still_undispatched = db
            .query_one_raw(grant())
            .await
            .unwrap()
            .unwrap()
            .try_get::<Option<Uuid>>("", "dispatch_key")
            .unwrap()
            .is_none();
        assert_eq!(db.execute_raw(restored()).await.unwrap().rows_affected(), 1);
        assert!(
            refused.unwrap().is_none(),
            "changed journal must not grant a Recovery stop"
        );
        assert!(
            still_undispatched,
            "the failed check must not consume the grant"
        );

        let work = agent
            .claim_native_recovery_drain(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(work.predecessor_pid, incumbent_pid);
        assert_eq!(work.work.candidate.rollout_id, recovery.rollout_id);
        assert_eq!(
            &work.work.candidate.assignments[0].candidate_artifact_digest,
            artifact
        );
        assert_eq!(work.work.predecessor.rollout_id, incumbent_id);
        assert!(work.work.remaining_window().is_some());
        assert_eq!(db.execute_raw(changed()).await.unwrap().rows_affected(), 1);
        let refused = agent.claim_native_recovery_drain(claim.clone()).await;
        assert_eq!(db.execute_raw(restored()).await.unwrap().rows_affected(), 1);
        assert!(
            refused.unwrap().is_none(),
            "an issued dispatch must recheck the live journal"
        );
        assert_eq!(
            rustok_core::migrations::observe_postgres_migration_journal(db)
                .await
                .unwrap(),
            journal
        );
        emit_stock_evidence(format_args!(
            "PASS: a changed PostgreSQL journal refused both initial Recovery dispatch and redispatch"
        ));

        let dispatched = db.query_one_raw(grant()).await.unwrap().unwrap();
        assert_eq!(
            dispatched
                .try_get::<Option<Uuid>>("", "dispatch_key")
                .unwrap(),
            Some(claim.dispatch_key)
        );
        assert_eq!(load_release_state(db, false).await.unwrap(), release);
        assert_eq!(
            load_rollout_state(db, false).await.unwrap().observed_id,
            Some(incumbent_id)
        );
        emit_stock_evidence(format_args!(
            "PASS: Content fixture issued a bounded Recovery dispatch for the live PID; serving stayed on the incumbent"
        ));
    }
}
