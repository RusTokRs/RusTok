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
    let runtime_manifest = std::env::var_os("RUSTOK_NATIVE_SUCCESSOR_TEST_MODULES_MANIFEST")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../modules.digital-case.toml")
        });
    let config = host.target.join("drain-agent.json");
    std::fs::write(
        &config,
        json!({
            "role": request, "port": port, "ready": ready, "receipt": receipt, "shutdown": shutdown,
            "environment": {
                "DATABASE_URL": successor.endpoint.as_str(), "RUSTOK_ENV": "browser-smoke",
                "RUSTOK_CONFIG_DIR": successor.config.path(),
                "RUSTOK_JWT_KEYRING_FILE": successor.config.path().join("jwt.json"),
                "RUSTOK_MODULES_MANIFEST": std::fs::canonicalize(runtime_manifest).unwrap(),
            }
        })
        .to_string(),
    )
    .unwrap();
    let agent = std::env::var_os("RUSTOK_NATIVE_STOCK_PAUSED_AGENT_TEST").unwrap();
    let mut supervisor = Command::new(std::fs::canonicalize(agent).unwrap())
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
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let pid: u32 = tokio::time::timeout(Duration::from_secs(22), async {
        loop {
            assert!(
                supervisor.try_wait().unwrap().is_none(),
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

    release_migration::register_predecessor_account(db, successor, port).await;

    let backup = if with_version_migration() {
        successor.config.path().join("predecessor.dump")
    } else {
        host.target.join("predecessor.dump")
    };
    let dump = std::env::var_os("RUSTOK_NATIVE_STOCK_TEST_PG_DUMP").unwrap();
    let output = Command::new(dump)
        .env_clear()
        .args(["--format=custom", "--dbname", successor.endpoint.as_str()])
        .arg("--file")
        .arg(&backup)
        .output()
        .await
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
        release_migration::rehearse_before_maintenance(db, successor, predecessor, &backup).await;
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
        assert!(supervisor.try_wait().unwrap().is_none());
        release_migration::verify_account(successor, port).await;
        std::fs::write(&shutdown, b"fixture cleanup").unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(17), supervisor.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        assert!(!receipt.exists());
        println!("PASS: incompatible predecessor rejected before maintenance authorization");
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
    Some(stopped)
}
