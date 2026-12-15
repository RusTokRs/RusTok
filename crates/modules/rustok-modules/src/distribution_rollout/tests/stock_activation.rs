//! Stock CLI activation on the live successor fixture. Earlier update gates
//! and the bridge still use the owner fixture, not the production node agent.
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};

use super::super::{load_release_state, load_rollout, load_rollout_state};
#[path = "stock_agent_exchange.rs"]
mod agent_exchange;
#[path = "stock_predecessor_drain.rs"]
mod predecessor_drain;
#[path = "stock_release_migration.rs"]
mod release_migration;
use agent_exchange::AgentExchange;
pub(super) use predecessor_drain::{file_digest, predecessor_binary, run_real_predecessor_drain};
pub(super) use release_migration::{record_compatible_release_evidence, with_version_migration};

pub(super) fn with_recovery_cli() -> bool {
    std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_CLI").is_some()
}

pub(super) fn with_recovery_execution() -> bool {
    std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_EXECUTE").is_some()
}

pub(super) fn with_agent_cutover() -> bool {
    std::env::var_os("RUSTOK_NATIVE_STOCK_AGENT_CUTOVER").is_some()
}
use super::{SignedSuccessorBootFixture, SuccessorBootFixture, Utc};
use crate::{
    CURRENT_OPERATIONS_TOOL_PROTOCOL, ModuleCommandContext, ModuleReconciliationPhase,
    ModuleStaticDistributionRolloutStatus, ModuleStaticNativeActivationReceipt,
    ModuleStaticNativeLaunchPlan, ModuleStaticNativePredecessorDrainReceipt,
    ModuleStaticNativeReadinessStatus, ModuleStaticNativeServingLease,
    OPERATIONS_TOOL_RELEASE_CONTRACT,
};

pub(super) const SCHEMA_EVIDENCE: &[u8] = b"fixture schema verification, not deployment authority";
pub(super) const RECOVERY_EVIDENCE: &[u8] = b"fixture recovery evidence, not a restorable backup";

pub(super) struct StockActivation {
    _controller: Child,
    cli: PathBuf,
    tls: PathBuf,
    root: PathBuf,
    endpoint: url::Url,
    controller_endpoint: String,
    tools: Value,
    launch: Value,
    target: PathBuf,
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn signed(payload: Value, key: &SigningKey) -> Value {
    let canonical = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
    json!({
        "payload": payload,
        "signature": STANDARD.encode(key.sign(&canonical).to_bytes()),
    })
}

/// Optional live SMTP check for Recovery without changing the stock runtime's
/// readiness policy or the configuration of the already serving fixture.
fn recovery_smtp_fixture(fixture: &SuccessorBootFixture) -> Option<tempfile::TempDir> {
    let port = std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_SMTP_PORT");
    let ca = std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_SMTP_CA");
    let (port, ca) = match (port, ca) {
        (None, None) => return None,
        (Some(port), Some(ca)) => (port, ca),
        _ => panic!("provide both the loopback SMTP port and fixture CA"),
    };
    let port = port.to_str().unwrap().parse::<u16>().unwrap();
    assert_ne!(port, 0);
    let ca = PathBuf::from(ca);
    assert!(ca.is_absolute());
    let ca = serde_json::to_string(&std::fs::read_to_string(ca).unwrap()).unwrap();
    let source = std::fs::read_to_string(fixture.config.path().join("browser-smoke.yaml")).unwrap();
    let original = "    email:\n      enabled: false\n      provider: none";
    assert_eq!(source.matches(original).count(), 1);
    let config = source.replacen(original, &format!(
        "    email:\n      enabled: true\n      provider: smtp\n      from: readiness@example.test\n      smtp:\n        host: localhost\n        port: {port}\n        ca_pem: {ca}",
    ), 1);
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("browser-smoke.yaml"), config).unwrap();
    Some(root)
}

fn public_key(key: &SigningKey) -> String {
    STANDARD.encode(key.verifying_key().to_bytes())
}

impl StockActivation {
    pub(super) async fn start(
        db: &DatabaseConnection,
        fixture: &SuccessorBootFixture,
        proof: &SignedSuccessorBootFixture,
    ) -> Option<Self> {
        let launch: Value =
            serde_json::from_slice(&std::fs::read(&proof.evidence_path).unwrap()).unwrap();
        Self::start_controller(
            db,
            fixture,
            proof.layout.root(),
            proof.operations_release_id,
            launch,
            false,
        )
        .await
    }

    async fn start_controller(
        db: &DatabaseConnection,
        fixture: &SuccessorBootFixture,
        root: &Path,
        operations_release_id: uuid::Uuid,
        launch: Value,
        drain: bool,
    ) -> Option<Self> {
        let path = std::env::var_os("RUSTOK_NATIVE_STOCK_ACTIVATION_FIXTURE")?;
        let tls = std::fs::canonicalize(path).unwrap();
        assert!(fixture.endpoint.path().starts_with("/native_boot_test_"));
        assert_eq!(fixture.endpoint.host_str(), Some("127.0.0.1"));
        let cli = std::fs::canonicalize(tls.join("rustok-cli")).unwrap();
        let controller =
            std::fs::canonicalize(tls.join("rustok-artifact-node-controller")).unwrap();
        let peer = std::fs::read_to_string(tls.join("allowed.sha256")).unwrap();
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        drop(socket);
        let root = root.to_path_buf();
        let target = root.join("stock-activation-fixture");
        std::fs::create_dir(&target).unwrap();
        let key = SigningKey::from_bytes(&[81; 32]);
        let now = Utc::now();
        // The fixture does not deliver a production operations package or
        // run a reconciler. The controller and optional agent run real code.
        let inert = target.join("not-an-operations-package");
        let content = b"stock activation controller identity fixture";
        std::fs::write(&inert, content).unwrap();
        let agent_image = std::env::var_os("RUSTOK_NATIVE_STOCK_PAUSED_AGENT_TEST")
            .map(|path| std::fs::canonicalize(path).unwrap())
            .unwrap_or_else(|| inert.clone());
        let release = signed(
            json!({
                "contract": OPERATIONS_TOOL_RELEASE_CONTRACT,
                "release_id": operations_release_id,
                "version": "stock-activation-fixture",
                "protocol_revision": CURRENT_OPERATIONS_TOOL_PROTOCOL,
                "package_digest": digest(content),
                "controller_digest": digest(&std::fs::read(&controller).unwrap()),
                "reconciler_digest": digest(content),
                "agent_digest": digest(&std::fs::read(&agent_image).unwrap()),
                "signer_key_digest": digest(key.verifying_key().as_bytes()),
                "issued_at": now - chrono::Duration::seconds(1),
                "expires_at": now + chrono::Duration::minutes(5),
            }),
            &key,
        );
        let identity = json!({
            "release": release,
            "trusted_signer_public_key": public_key(&key),
            "allowed_certificate_fingerprints": [peer.trim()]
        });
        let mut command = Command::new(&controller);
        command.env_clear();
        if std::env::var_os("RUSTOK_NATIVE_STOCK_PAUSED_AGENT_TEST").is_some() {
            let (peer_file, scope) = if drain {
                ("drainer.sha256", "drain")
            } else {
                ("executor.sha256", "execution")
            };
            let peer = std::fs::read_to_string(tls.join(peer_file)).unwrap();
            command
                .env(
                    "RUSTOK_ARTIFACT_NODE_CONTROLLER_DATABASE_URL",
                    fixture.endpoint.as_str(),
                )
                .env(
                    "RUSTOK_ARTIFACT_NODE_CONTROLLER_NATIVE_AGENT_IDENTITIES_JSON",
                    json!([{
                        "certificate_fingerprint": peer.trim(),
                        "node_id": launch["payload"]["node_id"],
                        "agent_id": "stock-launch-fixture",
                        "scope": scope,
                    }])
                    .to_string(),
                );
        } else {
            command.env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_DATABASE_URL",
                "invalid-ambient-dsn",
            );
        }
        let mut child = command
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_INSTALLER_IDENTITY_JSON",
                identity.to_string(),
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_LISTEN_ADDR",
                address.to_string(),
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_SERVER_CERT_PEM",
                tls.join("server.crt"),
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_SERVER_KEY_PEM",
                tls.join("server.key"),
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_CLIENT_CA_PEM",
                tls.join("ca.crt"),
            )
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                assert!(
                    child.try_wait().unwrap().is_none(),
                    "controller exited before binding"
                );
                if TcpStream::connect(address).await.is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        db.execute_unprepared(
            "CREATE TABLE IF NOT EXISTS fixture_stock_preserved_data (value TEXT NOT NULL);
             INSERT INTO fixture_stock_preserved_data
             SELECT 'before activation' WHERE NOT EXISTS (SELECT 1 FROM fixture_stock_preserved_data);",
        )
        .await
        .unwrap();
        Some(Self {
            _controller: child,
            cli,
            tls,
            root,
            endpoint: fixture.endpoint.clone(),
            controller_endpoint: format!("https://{address}"),
            launch,
            target,
            tools: json!({
                "release": release, "trusted_signer_public_key": public_key(&key),
                "package": inert, "controller": controller, "reconciler": inert, "agent": agent_image,
            }),
        })
    }

    fn cli_command(&self, action: &str) -> Command {
        let mut command = Command::new(&self.cli);
        command
            .env_clear()
            .env("RUSTOK_DATABASE_URL", "invalid-ambient-dsn")
            .env(
                "RUSTOK_STOCK_ACTIVATION_TEST_DATABASE",
                self.endpoint.as_str(),
            )
            .env(
                "RUSTOK_INSTALL_CONTROLLER_CLIENT_CERT_PEM",
                self.tls.join("allowed.crt"),
            )
            .env(
                "RUSTOK_INSTALL_CONTROLLER_CLIENT_KEY_PEM",
                self.tls.join("allowed.key"),
            )
            .env(
                "RUSTOK_INSTALL_CONTROLLER_SERVER_CA_PEM",
                self.tls.join("ca.crt"),
            )
            .env("RUSTOK_INSTALL_CONTROLLER_SERVER_DOMAIN", "localhost")
            .arg("install")
            .arg(action)
            .arg("--root")
            .arg(&self.root)
            .args([
                "--database-secret-ref",
                "env:RUSTOK_STOCK_ACTIVATION_TEST_DATABASE",
            ])
            .kill_on_drop(true);
        command
    }

    async fn cli(&self, action: &str, config: &Path, key: &str) -> Output {
        let mut command = self.cli_command(action);
        command
            .env("RUSTOK_INSTALL_UPDATE_ACTIVATION_CONFIG", config)
            .env("RUSTOK_INSTALL_ACTIVATION_SUPERVISOR_PUBLIC_KEY", key);
        tokio::time::timeout(Duration::from_secs(6), command.output())
            .await
            .unwrap()
            .unwrap()
    }

    pub(super) async fn verify_agent_update(
        &self,
        db: &DatabaseConnection,
        fixture: &SuccessorBootFixture,
        proof: &SignedSuccessorBootFixture,
        launch: &ModuleStaticNativeLaunchPlan,
        stop: &ModuleStaticNativePredecessorDrainReceipt,
        operator: &ModuleCommandContext,
    ) {
        let artifact = &launch.candidate_artifact_digest;
        let staged = proof.layout.deployment_cache_entry(artifact).unwrap();
        std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
        std::fs::copy(&fixture.binary, &staged).unwrap();
        rustok_runtime::materialize_role(
            &proof.layout,
            rustok_runtime::RoleMaterializationRequest {
                operation_id: launch.candidate.rollout_id,
                role: "monolith".into(),
                bundle_digest: launch.candidate.bundle_root_digest.clone(),
                artifact_digest: artifact.clone(),
            },
        )
        .unwrap();

        let (schema, backup) = if predecessor_binary().is_some() {
            (
                fixture.config.path().join("release-migration.json"),
                fixture.config.path().join("predecessor.dump"),
            )
        } else {
            let schema = self.target.join("fixture-schema");
            let backup = self.target.join("fixture-backup");
            std::fs::write(&schema, SCHEMA_EVIDENCE).unwrap();
            std::fs::write(&backup, RECOVERY_EVIDENCE).unwrap();
            (schema, backup)
        };
        let launch_config = self.target.join("launch-config.json");
        std::fs::write(
            &launch_config,
            json!({
                "controller_endpoint": self.controller_endpoint,
                "launch_file": proof.evidence_path,
                "schema_evidence": schema,
                "recovery_evidence": backup,
                "tools": self.tools,
            })
            .to_string(),
        )
        .unwrap();

        let handoff_path = self.target.join("authorized-launch.json");
        let shutdown = self.target.join("stop-test-agent");
        let config = self.target.join("agent-test.json");
        let manifest = std::env::var_os("RUSTOK_NATIVE_SUCCESSOR_TEST_MODULES_MANIFEST")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../modules.digital-case.toml")
            });
        let mut agent_config = json!({
            "stopped": stop,
            "shutdown": shutdown,
            "successor": {
                "handoff_file": handoff_path,
                "signed_evidence_file": proof.evidence_path,
                "operations_release_id": proof.operations_release_id,
                "loopback_port": fixture.port,
                "environment": {
                    "DATABASE_URL": self.endpoint.as_str(), "RUSTOK_ENV": "browser-smoke",
                    "RUSTOK_CONFIG_DIR": fixture.config.path(),
                    "RUSTOK_JWT_KEYRING_FILE": fixture.config.path().join("jwt.json"),
                    "RUSTOK_MODULES_MANIFEST": std::fs::canonicalize(manifest).unwrap(),
                },
            }
        });
        let exchange = with_agent_cutover()
            .then(|| AgentExchange::provision(self, &mut agent_config["successor"]));
        let recovery_exit = self.target.join("recovery-exit.json");
        if with_recovery_execution() {
            assert!(with_recovery_cli() && predecessor_binary().is_some() && exchange.is_some());
            assert!(std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_OWNER_DISPATCH").is_none(),
                "only the running agent may consume the Recovery dispatch");
            agent_config["successor"]["ingress"]["recovery_exit_file"] = json!(&recovery_exit);
        }
        std::fs::write(&config, agent_config.to_string()).unwrap();
        let test = std::env::var_os("RUSTOK_NATIVE_STOCK_PAUSED_AGENT_TEST").unwrap();
        let mut agent = Command::new(std::fs::canonicalize(test).unwrap())
            .args([
                "--ignored",
                "--exact",
                "--nocapture",
                "native_main::tests::stock_paused_successor_subprocess",
            ])
            .env_clear()
            .env("RUSTOK_STOCK_AGENT_TEST_CONFIG", config)
            .env("RUSTOK_INSTANCE_ROOT", &self.root)
            .env("RUSTOK_ARTIFACT_NODE_AGENT_NODE_ID", &stop.node_id)
            .env(
                "RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_ENDPOINT",
                &self.controller_endpoint,
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_CLIENT_CERT_PEM",
                self.tls.join("executor.crt"),
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_CLIENT_KEY_PEM",
                self.tls.join("executor.key"),
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_SERVER_CA_PEM",
                self.tls.join("ca.crt"),
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_SERVER_DOMAIN",
                "localhost",
            )
            .env(
                "RUSTOK_ARTIFACT_NODE_AGENT_LAUNCH_PUBLIC_KEY",
                &proof.public_key,
            )
            .kill_on_drop(true)
            .spawn()
            .unwrap();

        let fence = proof.layout.run().join("native-first-install.lock");
        let endpoint = ("127.0.0.1", fixture.port);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(agent.try_wait().unwrap().is_none());
        assert!(!fence.exists(), "agent tried to launch without a handoff");
        assert!(TcpStream::connect(endpoint).await.is_err());

        let mut command = self.cli_command("update-launch");
        command
            .env("RUSTOK_INSTALL_UPDATE_LAUNCH_CONFIG", launch_config)
            .env(
                "RUSTOK_INSTALL_LAUNCH_SUPERVISOR_PUBLIC_KEY",
                &proof.public_key,
            );
        let handoff: rustok_runtime::NativeUpdateLaunchHandoff = cli_json(
            tokio::time::timeout(Duration::from_secs(12), command.output())
                .await
                .unwrap()
                .unwrap(),
        );
        assert_eq!(handoff.rollout_id, launch.candidate.rollout_id);
        assert_eq!(handoff.drain_evidence_digest, stop.evidence_digest);
        let staging = self.target.join("launch-staging.json");
        std::fs::write(&staging, serde_json::to_vec(&handoff).unwrap()).unwrap();
        std::fs::hard_link(&staging, &handoff_path).unwrap();

        let (pid, dispatch_key) = tokio::time::timeout(Duration::from_secs(22), async {
            loop {
                assert!(agent.try_wait().unwrap().is_none(), "agent exited before confirmed boot");
                let row = db.query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT booted_pid, dispatch_key FROM module_static_native_launch_authorizations WHERE rollout_id = $1",
                    [handoff.rollout_id.into()],
                )).await.unwrap().unwrap();
                if let Some(pid) = row.try_get::<Option<i64>>("", "booted_pid").unwrap() {
                    break (u32::try_from(pid).unwrap(), row.try_get::<uuid::Uuid>("", "dispatch_key").unwrap());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }).await.unwrap();
        assert!(pid > 0);
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(agent.try_wait().unwrap().is_none());
        assert!(fence.is_file());
        assert!(
            TcpStream::connect(endpoint).await.is_err(),
            "no HTTP without workers"
        );
        let state = load_rollout_state(db, false).await.unwrap();
        assert_ne!(state.observed_id, Some(handoff.rollout_id));
        assert_eq!(
            load_rollout(db, handoff.rollout_id, false)
                .await
                .unwrap()
                .status,
            ModuleStaticDistributionRolloutStatus::Preparing
        );
        let rollback_probe = if let Some(exchange) = &exchange {
            exchange
                .activate_through_agent(
                    self,
                    db,
                    operator,
                    &backup,
                    crate::ModuleStaticNativeLaunchBootReceipt {
                        rollout_id: handoff.rollout_id,
                        node_id: stop.node_id.clone(),
                        dispatch_key,
                        signed_evidence_digest: handoff.signed_evidence_digest,
                        artifact_digest: artifact.clone(),
                        process_id: pid,
                    },
                )
                .await;
            assert!(
                agent.try_wait().unwrap().is_none(),
                "supervisor exited during serving"
            );
            if let Some(predecessor) = predecessor_binary() {
                release_migration::verify_account(fixture, exchange.port).await;
                let probe =
                    release_migration::RetainedPredecessorProbe::capture(db, exchange.port).await;
                if with_recovery_cli() {
                    predecessor_drain::verify_recovery_cli(
                        self,
                        db,
                        fixture,
                        proof,
                        operator,
                        &predecessor,
                        (handoff.rollout_id, pid),
                    )
                    .await;
                    if with_recovery_execution() {
                        assert!(
                            tokio::time::timeout(Duration::from_secs(20), agent.wait())
                                .await.unwrap().unwrap().success(),
                            "signed Recovery did not stop the active supervisor cleanly",
                        );
                        let record: Value = serde_json::from_slice(&std::fs::read(&recovery_exit).unwrap()).unwrap();
                        let incumbent = load_rollout(db, handoff.rollout_id, false).await.unwrap();
                        let heads = load_rollout_state(db, false).await.unwrap();
                        let pending = load_rollout(db, heads.desired_id.unwrap(), false).await.unwrap();
                        assert_eq!(heads.observed_id, Some(handoff.rollout_id));
                        assert_eq!(record["incumbent"]["rollout_id"], json!(handoff.rollout_id));
                        assert_eq!(record["incumbent"]["process_id"], json!(pid));
                        assert_eq!(record["incumbent"]["artifact_digest"], json!(artifact));
                        assert_eq!(record["recovery_rollout_id"], json!(pending.rollout_id));
                        assert_eq!(record["retained_artifact_digest"], file_digest(&predecessor));
                        assert_eq!(incumbent.status, ModuleStaticDistributionRolloutStatus::Converged);
                        assert_eq!(pending.status, ModuleStaticDistributionRolloutStatus::Preparing);
                        let row = db.query_one_raw(Statement::from_sql_and_values(
                            DbBackend::Postgres,
                            "SELECT dispatch_key FROM module_static_native_drain_authorizations WHERE rollout_id = $1",
                            [pending.rollout_id.into()],
                        )).await.unwrap().unwrap();
                        let key = row.try_get::<uuid::Uuid>("", "dispatch_key").unwrap();
                        assert_eq!(record["recovery_dispatch_key"], json!(key));
                        let rows = db.query_all_raw(Statement::from_sql_and_values(
                            DbBackend::Postgres,
                            "SELECT predecessor_rollout_id, predecessor_pid, idempotency_key,
                                    candidate_artifact_digest, predecessor_artifact_digest, request_digest
                             FROM module_static_native_predecessor_drains WHERE rollout_id = $1",
                            [pending.rollout_id.into()],
                        )).await.unwrap();
                        let [stored] = rows.as_slice() else { panic!("expected one durable Recovery exit") };
                        assert_eq!(stored.try_get::<uuid::Uuid>("", "predecessor_rollout_id").unwrap(), handoff.rollout_id);
                        assert_eq!(stored.try_get::<i64>("", "predecessor_pid").unwrap(), i64::from(pid));
                        assert_eq!(stored.try_get::<uuid::Uuid>("", "idempotency_key").unwrap(), key);
                        assert_eq!(stored.try_get::<String>("", "candidate_artifact_digest").unwrap(), file_digest(&predecessor));
                        assert_eq!(stored.try_get::<String>("", "predecessor_artifact_digest").unwrap(), artifact.as_str());
                        assert!(stored.try_get::<String>("", "request_digest").unwrap().starts_with("sha256:"));
                        println!("PASS: owner persisted the authenticated Recovery exit for the exact dispatch without activating the retained artifact");
                        if std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_LAUNCH_CLI").is_some() {
                            self.verify_recovery_launch_cli(db, fixture, proof, &pending, &incumbent, operator).await;
                        }
                        assert!(TcpStream::connect(endpoint).await.is_err());
                        assert!(TcpStream::connect(("127.0.0.1", exchange.port)).await.is_err());
                        println!("PASS: real Recovery closed ingress and cleanly stopped the exact Content PID; owner heads did not cut over");
                    } else {
                        assert!(
                            agent.try_wait().unwrap().is_none(),
                            "grant stopped the active supervisor"
                        );
                        let ready = reqwest::Client::builder()
                            .no_proxy()
                            .timeout(Duration::from_secs(3))
                            .build()
                            .unwrap()
                            .get(format!("http://127.0.0.1:{}/health/ready", exchange.port))
                            .send()
                            .await
                            .unwrap();
                        assert!(
                            ready.status().is_success(),
                            "Recovery grant closed public readiness"
                        );
                        release_migration::verify_account(fixture, exchange.port).await;
                    }
                }
                Some((probe, predecessor, exchange.port))
            } else {
                None
            }
        } else {
            None
        };
        if !with_recovery_execution() {
            std::fs::write(shutdown, b"fixture shutdown").unwrap();
        }
        assert!(
            tokio::time::timeout(Duration::from_secs(17), agent.wait())
                .await
                .unwrap()
                .unwrap()
                .success()
        );
        assert!(!fence.exists(), "clean exit should release the local fence");
        assert!(TcpStream::connect(endpoint).await.is_err());
        if let Some(exchange) = &exchange {
            assert!(
                TcpStream::connect(("127.0.0.1", exchange.port))
                    .await
                    .is_err()
            );
        }
        if let Some((probe, predecessor, old_ingress_port)) = rollback_probe {
            probe
                .verify_after_shutdown(db, fixture, &predecessor, old_ingress_port)
                .await;
        }
    }

    async fn verify_recovery_launch_cli(
        &self,
        db: &DatabaseConnection,
        fixture: &SuccessorBootFixture,
        proof: &SignedSuccessorBootFixture,
        pending: &crate::ModuleStaticDistributionRollout,
        incumbent: &crate::ModuleStaticDistributionRollout,
        operator: &ModuleCommandContext,
    ) {
        let artifact = &pending.assignments[0].candidate_artifact_digest;
        let maintained_backup = self.target.join("recovery-source.dump");
        let plan_config = self.target.join("recovery-launch-plan.json");
        let placement = &self.launch["payload"]["placement"];
        let target = &self.launch["payload"]["target"];
        let ops = &self.launch["payload"]["operations_release_id"];
        let node = &pending.assignments[0].node_id;
        std::fs::write(&plan_config, json!({
            "controller_endpoint": self.controller_endpoint, "tools": self.tools,
            "recovery_backup": maintained_backup, "inspection": {
                "node_id": node, "placement": placement, "target": target,
                "operations_release_id": ops, "candidate_artifact_digest": artifact,
                "recovery_backup_digest": file_digest(&maintained_backup)
            }
        }).to_string()).unwrap();
        let plan: Value = cli_json(self.cli_command("recovery-launch-plan")
            .env("RUSTOK_INSTALL_RECOVERY_DRAIN_CONFIG", &plan_config)
            .args(["--rollout-id", &pending.rollout_id.to_string()])
            .output().await.unwrap());
        assert_eq!(plan["rollout_id"], json!(pending.rollout_id));
        assert_eq!(plan["predecessor_rollout_id"], json!(incumbent.rollout_id));
        assert_eq!(plan["artifact_digest"], *artifact);
        let schema = self.target.join("recovery-launch-schema.json");
        let journal = rustok_core::migrations::observe_postgres_migration_journal(db).await.unwrap();
        std::fs::write(&schema, serde_json::to_vec(&journal).unwrap()).unwrap();
        let signed_launch = self.target.join("recovery-launch-evidence.json");
        let launch_config = self.target.join("recovery-launch-config.json");
        std::fs::write(&launch_config, json!({
            "controller_endpoint": self.controller_endpoint, "tools": self.tools,
            "launch_file": signed_launch, "schema_evidence": schema,
            "recovery_evidence": maintained_backup
        }).to_string()).unwrap();
        let signer = SigningKey::from_bytes(&[103; 32]);
        let now = Utc::now();
        let launch = |receipt: Value| json!({
            "contract": "rustok.core_recovery_launch", "launch_plan_digest": plan["launch_plan_digest"],
            "drain_evidence_digest": receipt, "rollout_id": pending.rollout_id,
            "predecessor_rollout_id": incumbent.rollout_id, "distribution_release_id": pending.distribution_release_id,
            "artifact_digest": artifact, "node_id": node, "actor_id": operator.actor_id,
            "policy_revision": pending.policy_revision, "placement": placement, "target": target,
            "operations_release_id": ops, "schema_evidence_digest": file_digest(&schema),
            "recovery_evidence_digest": file_digest(&maintained_backup),
            "signer_key_digest": digest(signer.verifying_key().as_bytes()),
            "issued_at": now, "expires_at": now + chrono::Duration::seconds(120),
        });
        let write = |payload| std::fs::write(&signed_launch, signed(payload, &signer).to_string()).unwrap();
        let command = |name: &str| {
            let mut cmd = self.cli_command(name);
            cmd.env("RUSTOK_INSTALL_RECOVERY_LAUNCH_CONFIG", &launch_config)
                .env("RUSTOK_INSTALL_RECOVERY_LAUNCH_SUPERVISOR_PUBLIC_KEY", public_key(&signer))
                .env("RUSTOK_INSTALL_UPDATE_LAUNCH_CONFIG", &launch_config)
                .env("RUSTOK_INSTALL_LAUNCH_SUPERVISOR_PUBLIC_KEY", public_key(&signer));
            cmd
        };
        write(launch(json!(format!("sha256:{}", "1".repeat(64)))));
        let refused = command("recovery-launch").output().await.unwrap();
        assert!(!refused.status.success(), "a signed launch for the wrong exit must be refused");
        let authorization = || Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT launch_plan_digest, dispatch_key, booted_pid FROM module_static_native_launch_authorizations WHERE rollout_id = $1",
            [pending.rollout_id.into()]);
        assert!(db.query_one_raw(authorization()).await.unwrap().is_none());
        write(launch(plan["drain_evidence_digest"].clone()));
        let refused = command("update-launch").output().await.unwrap();
        assert!(!refused.status.success(), "Recovery signature must not enter the Update launch channel");
        assert!(db.query_one_raw(authorization()).await.unwrap().is_none());
        let before = load_rollout_state(db, false).await.unwrap();
        let handoff: Value = cli_json(command("recovery-launch").output().await.unwrap());
        assert_eq!(handoff["rollout_id"], json!(pending.rollout_id));
        assert_eq!(handoff["drain_evidence_digest"], plan["drain_evidence_digest"]);
        assert_eq!(handoff, cli_json::<Value>(command("recovery-launch").output().await.unwrap()));
        let row = db.query_one_raw(authorization()).await.unwrap().unwrap();
        assert_eq!(json!(row.try_get::<String>("", "launch_plan_digest").unwrap()), plan["launch_plan_digest"]);
        assert!(row.try_get::<Option<uuid::Uuid>>("", "dispatch_key").unwrap().is_none());
        assert!(row.try_get::<Option<i64>>("", "booted_pid").unwrap().is_none());
        assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
        println!("PASS: signed Recovery launch bound to durable exit and retained artifact; no dispatch, boot, or cutover");
        let worker_plan = || {
            let mut command = self.cli_command("recovery-worker-plan");
            command.env("RUSTOK_INSTALL_RECOVERY_DRAIN_CONFIG", &plan_config)
                .args(["--rollout-id", &pending.rollout_id.to_string()]);
            command
        };
        let pending_plan = worker_plan().output().await.unwrap();
        assert!(!pending_plan.status.success(), "launch authorization is not a confirmed boot");
        if let Some(agent) = std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_BOOT_AGENT") {
            let row = db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT idempotency_key FROM module_static_native_predecessor_drains WHERE rollout_id = $1",
                [pending.rollout_id.into()],
            )).await.unwrap().unwrap();
            let exit_key = row.try_get::<uuid::Uuid>("", "idempotency_key").unwrap();
            rustok_runtime::materialize_role(&proof.layout, rustok_runtime::RoleMaterializationRequest {
                operation_id: pending.rollout_id, role: "monolith".into(),
                bundle_digest: pending.bundle_root_digest.clone(), artifact_digest: artifact.clone(),
            }).unwrap();
            let handoff_file = self.target.join("recovery-boot-handoff.json");
            let stopped_file = self.target.join("recovery-boot-stopped.json");
            let boot_file = self.target.join("recovery-boot-receipt.json");
            std::fs::write(&handoff_file, handoff.to_string()).unwrap();
            std::fs::write(&stopped_file, json!({
                "rollout_id": pending.rollout_id, "predecessor_rollout_id": incumbent.rollout_id,
                "node_id": node, "idempotency_key": exit_key, "evidence_digest": plan["drain_evidence_digest"]
            }).to_string()).unwrap();
            let manifest = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_SUCCESSOR_TEST_MODULES_MANIFEST").unwrap());
            let config = self.target.join("recovery-boot-config.json");
            let worker_delivery = self.target.join("recovery-worker-delivery.json");
            let readiness = self.target.join("recovery-readiness.json");
            let traffic_delivery = self.target.join("recovery-traffic-delivery.json");
            let exercise_traffic = std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_LOCAL_TRAFFIC").is_some();
            let exercise_workers = std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_WORKERS").is_some();
            let smtp_config = recovery_smtp_fixture(fixture);
            assert!(smtp_config.is_none() || exercise_workers, "SMTP readiness requires the worker phase");
            let recovery_config_dir = smtp_config.as_ref().map_or(fixture.config.path(), tempfile::TempDir::path);
            let mut settings = json!({
                "handoff_file": handoff_file, "signed_evidence_file": signed_launch,
                "stopped_receipt_file": stopped_file, "boot_receipt_file": boot_file,
                "loopback_port": fixture.port, "operations_release_id": ops,
                "environment": {
                    "DATABASE_URL": self.endpoint.as_str(), "RUSTOK_ENV": "browser-smoke",
                    "RUSTOK_CONFIG_DIR": recovery_config_dir,
                    "RUSTOK_JWT_KEYRING_FILE": fixture.config.path().join("jwt.json"),
                    "RUSTOK_MODULES_MANIFEST": std::fs::canonicalize(manifest).unwrap()
                }
            });
            if exercise_workers {
                settings["worker_handoff_file"] = json!(worker_delivery);
                settings["readiness_file"] = json!(readiness);
            }
            if exercise_traffic {
                assert!(exercise_workers && smtp_config.is_some()
                    && std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_TRAFFIC").is_some());
                settings["traffic_handoff_file"] = json!(traffic_delivery);
            }
            std::fs::write(&config, settings.to_string()).unwrap();
            let mut agent = Command::new(agent).env_clear()
                .env("RUSTOK_ARTIFACT_NODE_AGENT_MODE", "native_recovery_boot")
                .env("RUSTOK_ARTIFACT_NODE_AGENT_RECOVERY_BOOT_CONFIG", config)
                .env("RUSTOK_ARTIFACT_NODE_AGENT_RECOVERY_LAUNCH_PUBLIC_KEY", public_key(&signer))
                .env("RUSTOK_INSTANCE_ROOT", &self.root)
                .env("RUSTOK_ARTIFACT_NODE_AGENT_NODE_ID", node)
                .env("RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_ENDPOINT", &self.controller_endpoint)
                .env("RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_CLIENT_CERT_PEM", self.tls.join("executor.crt"))
                .env("RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_CLIENT_KEY_PEM", self.tls.join("executor.key"))
                .env("RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_SERVER_CA_PEM", self.tls.join("ca.crt"))
                .env("RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_SERVER_DOMAIN", "localhost")
                .kill_on_drop(true).spawn().unwrap();
            let boot = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    if boot_file.is_file() {
                        break serde_json::from_slice::<crate::ModuleStaticNativeLaunchBootReceipt>(
                            &std::fs::read(&boot_file).unwrap(),
                        ).unwrap();
                    }
                    assert!(agent.try_wait().unwrap().is_none(), "Recovery boot supervisor exited before acknowledgement");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }).await.unwrap();
            assert_eq!(boot.rollout_id, pending.rollout_id);
            assert_eq!(&boot.artifact_digest, artifact);
            let row = db.query_one_raw(authorization()).await.unwrap().unwrap();
            assert_eq!(row.try_get::<Option<i64>>("", "booted_pid").unwrap(), Some(i64::from(boot.process_id)));
            assert_eq!(row.try_get::<Option<uuid::Uuid>>("", "dispatch_key").unwrap(), Some(boot.dispatch_key));
            assert!(std::path::Path::new(&format!("/proc/{}", boot.process_id)).is_dir());
            assert!(TcpStream::connect(("127.0.0.1", fixture.port)).await.is_err());
            assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
            assert_eq!(rustok_core::migrations::observe_postgres_migration_journal(db).await.unwrap(), journal);
            let workers: Value = cli_json(worker_plan().output().await.unwrap());
            assert_eq!(workers["boot"], json!(boot));
            let worker_key = SigningKey::from_bytes(&[104; 32]);
            let worker_config = self.target.join("recovery-workers-config.json");
            let write = |contract: &str, pid: u32| {
                let now = Utc::now();
                let expiry = workers["launch_expires_at"].as_str().unwrap()
                    .parse::<chrono::DateTime<Utc>>().unwrap()
                    .min(now + chrono::Duration::seconds(20));
                let mut boot = workers["boot"].clone();
                boot["process_id"] = json!(pid);
                let evidence = signed(json!({
                    "contract": contract, "boot": boot,
                    "worker_plan_digest": workers["worker_plan_digest"], "actor_id": operator.actor_id,
                    "placement": placement, "target": target, "operations_release_id": ops,
                    "recovery_evidence_digest": file_digest(&maintained_backup),
                    "signer_key_digest": digest(worker_key.verifying_key().as_bytes()),
                    "issued_at": now, "expires_at": expiry,
                }), &worker_key);
                std::fs::write(&worker_config, json!({
                    "controller_endpoint": self.controller_endpoint, "workers": evidence,
                    "recovery_evidence": maintained_backup, "tools": self.tools,
                }).to_string()).unwrap();
            };
            let authorize_workers = |action: &str| {
                let mut cmd = self.cli_command(action);
                cmd.env("RUSTOK_INSTALL_RECOVERY_WORKERS_CONFIG", &worker_config)
                    .env("RUSTOK_INSTALL_RECOVERY_WORKERS_SUPERVISOR_PUBLIC_KEY", public_key(&worker_key))
                    .env("RUSTOK_INSTALL_UPDATE_WORKERS_CONFIG", &worker_config)
                    .env("RUSTOK_INSTALL_WORKERS_SUPERVISOR_PUBLIC_KEY", public_key(&worker_key));
                cmd
            };
            let worker_row = || Statement::from_sql_and_values(DbBackend::Postgres,
                "SELECT plan_digest, admission_key, consumed_at FROM module_static_native_worker_admissions WHERE rollout_id = $1",
                [pending.rollout_id.into()]);
            write("rustok.core_recovery_workers", boot.process_id + 1);
            assert!(!authorize_workers("recovery-workers").output().await.unwrap().status.success());
            write("rustok.core_update_workers", boot.process_id);
            assert!(!authorize_workers("recovery-workers").output().await.unwrap().status.success());
            assert!(!authorize_workers("update-workers").output().await.unwrap().status.success());
            write("rustok.core_recovery_workers", boot.process_id);
            assert!(!authorize_workers("update-workers").output().await.unwrap().status.success());
            assert!(db.query_one_raw(worker_row()).await.unwrap().is_none());

            let handoff: Value = cli_json(authorize_workers("recovery-workers").output().await.unwrap());
            assert_eq!(handoff["rollout_id"], json!(boot.rollout_id));
            assert_eq!(handoff["admission"]["process_id"], json!(boot.process_id));
            assert_eq!(handoff["admission"]["launch_dispatch"], json!(boot.dispatch_key));
            assert_eq!(handoff, cli_json::<Value>(authorize_workers("recovery-workers").output().await.unwrap()));
            let update_attempt = crate::consume_native_worker_admission(
                db,
                crate::ModuleStaticNativeWorkerConsumeCommand {
                    boot: boot.clone(),
                    admission_key: serde_json::from_value(handoff["admission"]["admission_key"].clone()).unwrap(),
                    worker_evidence_digest: serde_json::from_value(handoff["admission"]["worker_evidence_digest"].clone()).unwrap(),
                },
                |_| panic!("Update must not match a Recovery worker grant"),
            ).await;
            assert!(update_attempt.is_err());
            let row = db.query_one_raw(worker_row()).await.unwrap().unwrap();
            assert_eq!(json!(row.try_get::<String>("", "plan_digest").unwrap()), workers["worker_plan_digest"]);
            assert_eq!(json!(row.try_get::<uuid::Uuid>("", "admission_key").unwrap()), handoff["admission"]["admission_key"]);
            assert!(row.try_get::<Option<chrono::DateTime<Utc>>>("", "consumed_at").unwrap().is_none());
            assert!(TcpStream::connect(("127.0.0.1", fixture.port)).await.is_err());
            assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
            assert_eq!(rustok_core::migrations::observe_postgres_migration_journal(db).await.unwrap(), journal);
            println!("PASS: separately signed Recovery worker admission binds the retained PID; wrong PID and Update evidence refused; no start or cutover");
            if exercise_workers {
                // Deliver only after verifying that authorization alone
                // leaves both the durable worker receipt and listener closed.
                let temp = worker_delivery.with_extension("tmp");
                std::fs::write(&temp, handoff.to_string()).unwrap();
                std::fs::rename(temp, &worker_delivery).unwrap();
                let observation = tokio::time::timeout(Duration::from_secs(35), async {
                    loop {
                        if readiness.is_file() {
                            break serde_json::from_slice::<crate::ModuleStaticNativeReadinessObservation>(
                                &std::fs::read(&readiness).unwrap(),
                            ).unwrap();
                        }
                        assert!(agent.try_wait().unwrap().is_none(), "Recovery agent exited before diagnostic evidence");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }).await.unwrap();
                assert_eq!(observation.boot, boot);
                assert_eq!(observation.loopback_port, fixture.port);
                assert_eq!(json!(observation.worker_admission_key), handoff["admission"]["admission_key"]);
                assert!(matches!(observation.status, ModuleStaticNativeReadinessStatus::Ok | ModuleStaticNativeReadinessStatus::Degraded));
                if smtp_config.is_some() {
                    assert_eq!(observation.status, ModuleStaticNativeReadinessStatus::Ok,
                        "Recovery must probe the live fixture SMTP relay");
                }
                let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
                let base = format!("http://127.0.0.1:{}", fixture.port);
                let response = http.get(format!("{base}/health")).send().await.unwrap();
                assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
                for path in ["/api/graphql", "/api/auth/login"] {
                    let response = http.post(format!("{base}{path}")).json(&json!({})).send().await.unwrap();
                    assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE, "{path} is a traffic-gated route");
                }
                let row = db.query_one_raw(worker_row()).await.unwrap().unwrap();
                let consumed_at = row.try_get::<Option<chrono::DateTime<Utc>>>("", "consumed_at").unwrap().unwrap();
                assert!(consumed_at <= observation.checked_at);
                let replay = crate::consume_native_recovery_worker_admission(
                    db,
                    crate::ModuleStaticNativeWorkerConsumeCommand {
                        boot: boot.clone(),
                        admission_key: observation.worker_admission_key,
                        worker_evidence_digest: serde_json::from_value(handoff["admission"]["worker_evidence_digest"].clone()).unwrap(),
                    },
                    |_| panic!("Recovery can consume a worker grant only once"),
                ).await;
                assert!(replay.is_err());
                assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
                assert_eq!(rustok_core::migrations::observe_postgres_migration_journal(db).await.unwrap(), journal);
                println!("PASS: retained Content PID consumed Recovery worker admission once and reported {:?} diagnostics; business routes returned 503; journal and rollout unchanged", observation.status);
                if std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_TRAFFIC").is_some() {
                    let grant = self.verify_recovery_traffic_cli(db, fixture, operator, &readiness, &observation).await;
                    if exercise_traffic {
                        self.verify_recovery_traffic_window(db, fixture, &traffic_delivery, &grant).await;
                    }
                    assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
                    assert_eq!(rustok_core::migrations::observe_postgres_migration_journal(db).await.unwrap(), journal);
                }

            }
            let killed = Command::new("/bin/kill").args(["-TERM", &agent.id().unwrap().to_string()]).status().await.unwrap();
            assert!(killed.success());
            assert!(tokio::time::timeout(Duration::from_secs(18), agent.wait()).await.unwrap().unwrap().success());
            assert!(!std::path::Path::new(&format!("/proc/{}", boot.process_id)).exists());
            assert!(TcpStream::connect(("127.0.0.1", fixture.port)).await.is_err());
            println!("PASS: agent booted and acknowledged the exact retained Content PID with no listener, workers or cutover before worker delivery");
        }
    }

    async fn verify_recovery_traffic_cli(
        &self,
        db: &DatabaseConnection,
        fixture: &SuccessorBootFixture,
        operator: &ModuleCommandContext,
        readiness: &Path,
        observation: &crate::ModuleStaticNativeReadinessObservation,
    ) -> crate::ModuleStaticNativeTrafficHandoff {
        assert_eq!(observation.status, ModuleStaticNativeReadinessStatus::Ok);
        let mut degraded = observation.clone();
        degraded.status = ModuleStaticNativeReadinessStatus::Degraded;
        let degraded_file = self.target.join("recovery-traffic-degraded.json");
        std::fs::write(&degraded_file, serde_json::to_vec(&degraded).unwrap()).unwrap();
        let mut stale = observation.clone();
        stale.checked_at -= chrono::Duration::seconds(21);
        let stale_file = self.target.join("recovery-traffic-stale.json");
        std::fs::write(&stale_file, serde_json::to_vec(&stale).unwrap()).unwrap();

        let config = self.target.join("recovery-traffic-config.json");
        let attestation = self.target.join("recovery-traffic-attestation.json");
        let signer = SigningKey::from_bytes(&[105; 32]);
        let signer_key = public_key(&signer);
        let placement = &self.launch["payload"]["placement"];
        let target = &self.launch["payload"]["target"];
        let operations = &self.launch["payload"]["operations_release_id"];
        let configure = |observation_file: &Path| {
            std::fs::write(&config, json!({
                "controller_endpoint": self.controller_endpoint, "tools": self.tools,
                "placement": placement, "target": target,
                "observation_file": observation_file, "traffic_file": attestation,
            }).to_string()).unwrap();
        };
        let command = |action: &str| {
            let mut command = self.cli_command(action);
            command.env("RUSTOK_INSTALL_RECOVERY_TRAFFIC_CONFIG", &config)
                .env("RUSTOK_INSTALL_RECOVERY_TRAFFIC_SUPERVISOR_PUBLIC_KEY", &signer_key)
                .env("RUSTOK_INSTALL_UPDATE_TRAFFIC_CONFIG", &config)
                .env("RUSTOK_INSTALL_TRAFFIC_SUPERVISOR_PUBLIC_KEY", &signer_key);
            command
        };
        for file in [&degraded_file, &stale_file] {
            configure(file);
            assert!(!command("recovery-traffic-plan").output().await.unwrap().status.success());
        }
        configure(readiness);
        assert!(!command("update-traffic-plan").output().await.unwrap().status.success());
        let plan: Value = cli_json(command("recovery-traffic-plan").output().await.unwrap());
        assert_eq!(plan["observation"], json!(observation));
        let write = |contract: &str, allow_degraded: bool| {
            let now = Utc::now();
            let approval = signed(json!({
                "contract": contract, "observation": observation,
                "traffic_plan_digest": plan["traffic_plan_digest"], "actor_id": operator.actor_id,
                "placement": placement, "target": target, "operations_release_id": operations,
                "allow_degraded": allow_degraded,
                "signer_key_digest": digest(signer.verifying_key().as_bytes()),
                "issued_at": now, "expires_at": now + chrono::Duration::seconds(9),
            }), &signer);
            std::fs::write(&attestation, approval.to_string()).unwrap();
        };
        let row = || Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT idempotency_key, consumed_at FROM module_static_native_traffic_authorizations WHERE rollout_id = $1",
            [observation.boot.rollout_id.into()]);
        write("rustok.core_update_traffic", false);
        assert!(!command("recovery-traffic").output().await.unwrap().status.success());
        write("rustok.core_recovery_traffic", true);
        assert!(!command("recovery-traffic").output().await.unwrap().status.success());
        write("rustok.core_recovery_traffic", false);
        assert!(!command("update-traffic").output().await.unwrap().status.success());
        assert!(db.query_one_raw(row()).await.unwrap().is_none());

        let grant: crate::ModuleStaticNativeTrafficHandoff =
            cli_json(command("recovery-traffic").output().await.unwrap());
        assert_eq!(&grant.observation, observation);
        assert_eq!(grant, cli_json(command("recovery-traffic").output().await.unwrap()));
        let update = crate::consume_native_traffic(db, &crate::ModuleStaticNativeTrafficCommand {
            boot: observation.boot.clone(), worker_admission_key: observation.worker_admission_key,
            decision_key: grant.decision_key, attestation_digest: grant.attestation_digest.clone(),
            loopback_port: observation.loopback_port,
        }).await;
        assert!(update.is_err());
        let stored = db.query_one_raw(row()).await.unwrap().unwrap();
        assert_eq!(stored.try_get::<uuid::Uuid>("", "idempotency_key").unwrap(), grant.decision_key);
        assert!(stored.try_get::<Option<chrono::DateTime<Utc>>>("", "consumed_at").unwrap().is_none());

        let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        let response = http.post(format!("http://127.0.0.1:{}/api/graphql", fixture.port))
            .json(&json!({})).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        println!("PASS: separate Recovery traffic grant recorded for the healthy retained PID, expired and degraded samples denied, Update refused, routes still closed");
        grant
    }

    async fn verify_recovery_traffic_window(
        &self,
        db: &DatabaseConnection,
        fixture: &SuccessorBootFixture,
        delivery: &Path,
        grant: &crate::ModuleStaticNativeTrafficHandoff,
    ) {
        let temp = delivery.with_extension("tmp");
        std::fs::write(&temp, serde_json::to_vec(grant).unwrap()).unwrap();
        std::fs::rename(temp, delivery).unwrap();

        let http = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        let base = format!("http://127.0.0.1:{}", fixture.port);
        let normal_health = format!("{base}/health");
        tokio::time::timeout(Duration::from_secs(6), async {
            loop {
                if let Ok(reply) = http.get(&normal_health).send().await
                    && reply.status().is_success()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }).await.unwrap();
        assert!(Utc::now() < grant.expires_at);
        // Use existing persisted credentials through the real business routes,
        // not just readiness or a programmatic admission flag.
        release_migration::verify_account(fixture, fixture.port).await;
        let row = db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT consumed_at FROM module_static_native_traffic_authorizations WHERE rollout_id = $1 AND idempotency_key = $2",
            [grant.observation.boot.rollout_id.into(), grant.decision_key.into()],
        )).await.unwrap().unwrap();
        let consumed_at = row.try_get::<Option<chrono::DateTime<Utc>>>("", "consumed_at").unwrap().unwrap();
        assert!(consumed_at < grant.expires_at);
        let command = crate::ModuleStaticNativeTrafficCommand {
            boot: grant.observation.boot.clone(),
            worker_admission_key: grant.observation.worker_admission_key,
            decision_key: grant.decision_key,
            attestation_digest: grant.attestation_digest.clone(),
            loopback_port: grant.observation.loopback_port,
        };
        assert!(crate::consume_native_recovery_traffic(db, &command).await.is_err());

        if let Ok(remaining) = (grant.expires_at - Utc::now()).to_std() {
            tokio::time::sleep(remaining).await;
        }
        assert_eq!(http.get(&normal_health).send().await.unwrap().status(),
            reqwest::StatusCode::SERVICE_UNAVAILABLE);
        let gql = http.post(format!("{base}/api/graphql")).json(&json!({})).send().await.unwrap();
        assert_eq!(gql.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        let diagnostic = http.get(format!("{base}/health/ready")).send().await.unwrap();
        assert_eq!(diagnostic.json::<Value>().await.unwrap(), json!({"status": "ok"}));
        assert!(crate::revalidate_native_recovery_traffic(db, &command).await.is_err());
        assert!(PathBuf::from(format!("/proc/{}", grant.observation.boot.process_id)).is_dir());
        println!("PASS: exact retained Content PID consumed one loopback traffic grant, served existing accounts, and closed business routes by expiry while diagnostics stayed ok");
    }

    pub(super) async fn activate(
        &self,
        db: &DatabaseConnection,
        operator: &ModuleCommandContext,
        renewed: &ModuleStaticNativeServingLease,
    ) {
        let rollout = renewed.bridge.boot.rollout_id;
        let node = &renewed.bridge.boot.node_id;
        let key = SigningKey::from_bytes(&[82; 32]);
        let key_text = public_key(&key);
        let cfg = self.target.join("config.json");
        let approval = self.target.join("approval.json");
        let placement = &self.launch["payload"]["placement"];
        let target = &self.launch["payload"]["target"];
        std::fs::write(
            &cfg,
            json!({
                "controller_endpoint": self.controller_endpoint,
                "placement": placement, "target": target, "tools": self.tools,
                "node_id": node, "rollout_id": rollout, "lease_key": renewed.lease_key,
                "activation_file": approval,
            })
            .to_string(),
        )
        .unwrap();

        let result = self.cli("update-activate-plan", &cfg, &key_text).await;
        let plan: Value = cli_json(result);
        assert_eq!(plan["lease"], serde_json::to_value(renewed).unwrap());
        let payload = json!({
            "contract": "rustok.core_update_activation",
            "rollout_id": rollout, "lease_key": renewed.lease_key,
            "expected_generation": renewed.generation, "observation_digest": plan["observation_digest"],
            "artifact_digest": renewed.bridge.boot.artifact_digest,
            "node_id": node, "actor_id": operator.actor_id,
            "placement": placement, "target": target,
            "operations_release_id": &self.launch["payload"]["operations_release_id"],
            "signer_key_digest": digest(key.verifying_key().as_bytes()),
            "allow_degraded": renewed.bridge.approved_readiness_status == ModuleStaticNativeReadinessStatus::Degraded,
            "issued_at": Utc::now(), "expires_at": renewed.expires_at,
        });
        if !with_agent_cutover() {
            let mut stale = payload.clone();
            stale["expected_generation"] = json!(renewed.generation + 1);
            std::fs::write(&approval, signed(stale, &key).to_string()).unwrap();
            let stale = self.cli("update-activate", &cfg, &key_text).await;
            let stderr = String::from_utf8_lossy(&stale.stderr);
            assert!(
                !stale.status.success(),
                "signed stale generation was accepted"
            );
            assert!(stderr.contains("native activation denied"), "{stderr}");
            assert_eq!(
                load_rollout(db, rollout, false).await.unwrap().status,
                ModuleStaticDistributionRolloutStatus::Preparing
            );
        }

        std::fs::write(&approval, signed(payload, &key).to_string()).unwrap();
        let result = self.cli("update-activate", &cfg, &key_text).await;
        let receipt: ModuleStaticNativeActivationReceipt = cli_json(result);
        assert!(receipt.created);
        assert_eq!(receipt.rollout_id, rollout);
        assert_eq!(receipt.lease_key, renewed.lease_key);
        assert_eq!(receipt.activation_generation, renewed.generation);
        let result = self.cli("update-activate", &cfg, &key_text).await;
        let replay: ModuleStaticNativeActivationReceipt = cli_json(result);
        assert_eq!(
            replay,
            ModuleStaticNativeActivationReceipt {
                created: false,
                ..receipt
            }
        );

        let state = load_rollout_state(db, false).await.unwrap();
        assert_eq!(state.converged_id(), Some(rollout));
        let durable = load_rollout(db, rollout, false).await.unwrap();
        assert_eq!(
            durable.status,
            ModuleStaticDistributionRolloutStatus::Converged
        );
        assert_eq!(
            durable.assignments[0].phase,
            ModuleReconciliationPhase::Active
        );
        assert_eq!(
            load_release_state(db, false)
                .await
                .unwrap()
                .active_release_id,
            Some(durable.distribution_release_id)
        );
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT COUNT(*) AS events FROM sys_events WHERE payload->>'trace_id' = $1",
                vec![format!("native-update-activation:{rollout}").into()],
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "events").unwrap(), 3);
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT value FROM fixture_stock_preserved_data",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            row.try_get::<String>("", "value").unwrap(),
            "before activation"
        );
    }
}

fn cli_json<T: serde::de::DeserializeOwned>(output: Output) -> T {
    assert!(
        output.status.success(),
        "stock activation CLI: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "CLI did not return a receipt or plan: {error}; {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}
