//! Stock CLI activation on the live successor fixture. Earlier update gates
//! and the bridge still use the owner fixture, not the production node agent.
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signer, SigningKey};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpStream;
use tokio::process::Command;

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

// These opt-in stock fixtures produce explicit PASS records for the rollout
// evidence collector. Keep the existing stdout protocol in one narrow sink.
#[expect(
    clippy::print_stdout,
    reason = "Stock rollout verification collects these stdout PASS records"
)]
fn emit_stock_evidence(args: std::fmt::Arguments<'_>) {
    println!("{args}");
}

pub(super) fn with_recovery_cli() -> bool {
    std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_CLI").is_some()
}

pub(super) fn with_recovery_execution() -> bool {
    std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_EXECUTE").is_some()
}

pub(super) fn with_recovery_serving_cutover() -> bool {
    std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_SERVING_CUTOVER").is_some()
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
    database: rustok_test_utils::postgres_fixture::PostgresDatabase,
    controller: rustok_test_utils::postgres_fixture::PostgresChild,
    cli: PathBuf,
    tls: PathBuf,
    root: PathBuf,
    endpoint: url::Url,
    controller_endpoint: String,
    tools: Value,
    launch: Value,
    target: PathBuf,
}

// Prevent the numerous CLI calls from bypassing process ownership through
// Command::output, including chained argument/env configuration.
struct RegisteredStockCli {
    command: Command,
    database: rustok_test_utils::postgres_fixture::PostgresDatabase,
}

impl RegisteredStockCli {
    fn env(
        &mut self,
        key: impl AsRef<std::ffi::OsStr>,
        value: impl AsRef<std::ffi::OsStr>,
    ) -> &mut Self {
        self.command.env(key, value);
        self
    }

    fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        self.command.args(args);
        self
    }

    async fn output(&mut self) -> std::io::Result<Output> {
        self.command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = self.database.spawn_child(&mut self.command)?;
        tokio::time::timeout(
            Duration::from_secs(60),
            child.wait_with_output_bounded(4 * 1024 * 1024),
        )
        .await
        .map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::TimedOut, "stock CLI output timed out")
        })?
    }
}

#[cfg(unix)]
pub(super) async fn assert_registered_stock_cli_contract(
    database: &rustok_test_utils::postgres_fixture::PostgresDatabase,
) {
    let mut command = Command::new("sh");
    command.env_clear();
    let mut cli = RegisteredStockCli {
        command,
        database: database.clone(),
    };
    let output = cli
        .args([
            "-c",
            r#"printf '%s' "$RUSTOK_FIXTURE_VALUE"; printf stderr >&2"#,
        ])
        .env("RUSTOK_FIXTURE_VALUE", "registered")
        .output()
        .await
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"registered");
    assert_eq!(output.stderr, b"stderr");

    let mut cli = RegisteredStockCli {
        command: Command::new("sh"),
        database: database.clone(),
    };
    let denied = cli.args(["-c", "exit 7"]).output().await.unwrap();
    assert_eq!(denied.status.code(), Some(7));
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
        command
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
            .kill_on_drop(true);
        let child = fixture.database.spawn_child(&mut command).unwrap();
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                assert!(
                    child.try_wait().await.unwrap().is_none(),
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
            database: fixture.database.clone(),
            controller: child,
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

    fn cli_command(&self, action: &str) -> RegisteredStockCli {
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
        RegisteredStockCli {
            command,
            database: self.database.clone(),
        }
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

    pub(super) async fn stop_controller(&self) {
        self.controller.terminate().await.unwrap();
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
                    "RUSTOK_MODULES_MANIFEST": &fixture.manifest,
                },
            }
        });
        let exchange = with_agent_cutover()
            .then(|| AgentExchange::provision(self, &mut agent_config["successor"]));
        let recovery_exit = self.target.join("recovery-exit.json");
        let recovery_controller_loss =
            std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_BRIDGE_DROP_CONTROLLER").is_some();
        if recovery_controller_loss {
            assert!(
                with_recovery_execution()
                    && std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_LAUNCH_CLI").is_some()
                    && std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_BOOT_AGENT").is_some()
                    && std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_BRIDGE").is_some(),
                "controller-loss evidence requires the actual managed Recovery bridge"
            );
        }
        if with_recovery_execution() {
            assert!(with_recovery_cli() && predecessor_binary().is_some() && exchange.is_some());
            assert!(
                std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_OWNER_DISPATCH").is_none(),
                "only the running agent may consume the Recovery dispatch"
            );
            agent_config["successor"]["ingress"]["recovery_exit_file"] = json!(&recovery_exit);
        }
        std::fs::write(&config, agent_config.to_string()).unwrap();
        let test = std::env::var_os("RUSTOK_NATIVE_STOCK_PAUSED_AGENT_TEST").unwrap();
        let mut agent_command = Command::new(std::fs::canonicalize(test).unwrap());
        agent_command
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
            .kill_on_drop(true);
        let agent = fixture
            .database
            .spawn_child_with_completion_contract(&mut agent_command)
            .unwrap();

        let fence = proof.layout.run().join("native-first-install.lock");
        let endpoint = ("127.0.0.1", fixture.port);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(agent.try_wait().await.unwrap().is_none());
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
                assert!(agent.try_wait().await.unwrap().is_none(), "agent exited before confirmed boot");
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
        assert!(agent.try_wait().await.unwrap().is_none());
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
                agent.try_wait().await.unwrap().is_none(),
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
                        (handoff.rollout_id, pid, exchange.port),
                    )
                    .await;
                    if with_recovery_execution() {
                        assert!(
                            tokio::time::timeout(Duration::from_secs(20), agent.wait())
                                .await
                                .unwrap()
                                .unwrap()
                                .success(),
                            "signed Recovery did not stop the active supervisor cleanly",
                        );
                        let record: Value =
                            serde_json::from_slice(&std::fs::read(&recovery_exit).unwrap())
                                .unwrap();
                        let incumbent = load_rollout(db, handoff.rollout_id, false).await.unwrap();
                        let heads = load_rollout_state(db, false).await.unwrap();
                        let pending = load_rollout(db, heads.desired_id.unwrap(), false)
                            .await
                            .unwrap();
                        assert_eq!(heads.observed_id, Some(handoff.rollout_id));
                        assert_eq!(record["incumbent"]["rollout_id"], json!(handoff.rollout_id));
                        assert_eq!(record["incumbent"]["process_id"], json!(pid));
                        assert_eq!(record["incumbent"]["artifact_digest"], json!(artifact));
                        assert_eq!(record["recovery_rollout_id"], json!(pending.rollout_id));
                        assert_eq!(
                            record["retained_artifact_digest"],
                            file_digest(&predecessor)
                        );
                        assert_eq!(
                            incumbent.status,
                            ModuleStaticDistributionRolloutStatus::Converged
                        );
                        assert_eq!(
                            pending.status,
                            ModuleStaticDistributionRolloutStatus::Preparing
                        );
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
                        let [stored] = rows.as_slice() else {
                            panic!("expected one durable Recovery exit")
                        };
                        assert_eq!(
                            stored
                                .try_get::<uuid::Uuid>("", "predecessor_rollout_id")
                                .unwrap(),
                            handoff.rollout_id
                        );
                        assert_eq!(
                            stored.try_get::<i64>("", "predecessor_pid").unwrap(),
                            i64::from(pid)
                        );
                        assert_eq!(
                            stored.try_get::<uuid::Uuid>("", "idempotency_key").unwrap(),
                            key
                        );
                        assert_eq!(
                            stored
                                .try_get::<String>("", "candidate_artifact_digest")
                                .unwrap(),
                            file_digest(&predecessor)
                        );
                        assert_eq!(
                            stored
                                .try_get::<String>("", "predecessor_artifact_digest")
                                .unwrap(),
                            artifact.as_str()
                        );
                        assert!(
                            stored
                                .try_get::<String>("", "request_digest")
                                .unwrap()
                                .starts_with("sha256:")
                        );
                        emit_stock_evidence(format_args!(
                            "PASS: owner persisted the authenticated Recovery exit for the exact dispatch without activating the retained artifact"
                        ));
                        if std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_LAUNCH_CLI").is_some() {
                            self.verify_recovery_launch_cli(
                                db, fixture, proof, &pending, &incumbent, operator, &probe,
                            )
                            .await;
                        }
                        assert!(TcpStream::connect(endpoint).await.is_err());
                        assert!(
                            TcpStream::connect(("127.0.0.1", exchange.port))
                                .await
                                .is_err()
                        );
                        emit_stock_evidence(format_args!(
                            "PASS: real Recovery closed incumbent ingress and cleanly stopped the exact successor PID"
                        ));
                    } else {
                        assert!(
                            agent.try_wait().await.unwrap().is_none(),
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
        if recovery_controller_loss {
            // The Update agent settled its authorized stop, but the later
            // Recovery agent lost its owner connection. Its ordinary child
            // exit is not permission to clear the shared local launch fence.
            assert!(
                fence.is_file(),
                "Recovery control loss must retain the local fence"
            );
        } else {
            assert!(!fence.exists(), "clean exit should release the local fence");
        }
        assert!(TcpStream::connect(endpoint).await.is_err());
        if let Some(exchange) = &exchange {
            assert!(
                TcpStream::connect(("127.0.0.1", exchange.port))
                    .await
                    .is_err()
            );
        }
        agent.confirm_descendant_completion().await.unwrap();
        if recovery_controller_loss {
            assert!(rollback_probe.is_some());
            // Never start the normal-serving fixture host around a retained
            // launch fence. The inner Recovery test already proved the exact
            // child stopped, ingress closed, journal and owner heads unchanged.
            emit_stock_evidence(format_args!(
                "PASS: Recovery controller loss retained the local launch fence; no follow-up host launched"
            ));
        } else if with_recovery_serving_cutover() {
            assert!(rollback_probe.is_some());
            // The actual managed retained PID has already read and written
            // the database after owner activation. No ordinary restart.
        } else if let Some((probe, predecessor, old_ingress_port)) = rollback_probe {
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
        probe: &release_migration::RetainedPredecessorProbe,
    ) {
        let artifact = &pending.assignments[0].candidate_artifact_digest;
        let maintained_backup = self.target.join("recovery-source.dump");
        let plan_config = self.target.join("recovery-launch-plan.json");
        let placement = &self.launch["payload"]["placement"];
        let target = &self.launch["payload"]["target"];
        let ops = &self.launch["payload"]["operations_release_id"];
        let node = &pending.assignments[0].node_id;
        std::fs::write(
            &plan_config,
            json!({
                "controller_endpoint": self.controller_endpoint, "tools": self.tools,
                "recovery_backup": maintained_backup, "inspection": {
                    "node_id": node, "placement": placement, "target": target,
                    "operations_release_id": ops, "candidate_artifact_digest": artifact,
                    "recovery_backup_digest": file_digest(&maintained_backup)
                }
            })
            .to_string(),
        )
        .unwrap();
        let plan: Value = cli_json(
            self.cli_command("recovery-launch-plan")
                .env("RUSTOK_INSTALL_RECOVERY_DRAIN_CONFIG", &plan_config)
                .args(["--rollout-id", &pending.rollout_id.to_string()])
                .output()
                .await
                .unwrap(),
        );
        assert_eq!(plan["rollout_id"], json!(pending.rollout_id));
        assert_eq!(plan["predecessor_rollout_id"], json!(incumbent.rollout_id));
        assert_eq!(plan["artifact_digest"], *artifact);
        let schema = self.target.join("recovery-launch-schema.json");
        let journal = rustok_core::migrations::observe_postgres_migration_journal(db)
            .await
            .unwrap();
        std::fs::write(&schema, serde_json::to_vec(&journal).unwrap()).unwrap();
        let signed_launch = self.target.join("recovery-launch-evidence.json");
        let launch_config = self.target.join("recovery-launch-config.json");
        std::fs::write(
            &launch_config,
            json!({
                "controller_endpoint": self.controller_endpoint, "tools": self.tools,
                "launch_file": signed_launch, "schema_evidence": schema,
                "recovery_evidence": maintained_backup
            })
            .to_string(),
        )
        .unwrap();
        let signer = SigningKey::from_bytes(&[103; 32]);
        let now = Utc::now();
        let launch = |receipt: Value| {
            json!({
                "contract": "rustok.core_recovery_launch", "launch_plan_digest": plan["launch_plan_digest"],
                "drain_evidence_digest": receipt, "rollout_id": pending.rollout_id,
                "predecessor_rollout_id": incumbent.rollout_id, "distribution_release_id": pending.distribution_release_id,
                "artifact_digest": artifact, "node_id": node, "actor_id": operator.actor_id,
                "policy_revision": pending.policy_revision, "placement": placement, "target": target,
                "operations_release_id": ops, "schema_evidence_digest": file_digest(&schema),
                "recovery_evidence_digest": file_digest(&maintained_backup),
                "signer_key_digest": digest(signer.verifying_key().as_bytes()),
                "issued_at": now, "expires_at": now + chrono::Duration::seconds(120),
            })
        };
        let write =
            |payload| std::fs::write(&signed_launch, signed(payload, &signer).to_string()).unwrap();
        let command = |name: &str| {
            let mut cmd = self.cli_command(name);
            cmd.env("RUSTOK_INSTALL_RECOVERY_LAUNCH_CONFIG", &launch_config)
                .env(
                    "RUSTOK_INSTALL_RECOVERY_LAUNCH_SUPERVISOR_PUBLIC_KEY",
                    public_key(&signer),
                )
                .env("RUSTOK_INSTALL_UPDATE_LAUNCH_CONFIG", &launch_config)
                .env(
                    "RUSTOK_INSTALL_LAUNCH_SUPERVISOR_PUBLIC_KEY",
                    public_key(&signer),
                );
            cmd
        };
        write(launch(json!(format!("sha256:{}", "1".repeat(64)))));
        let refused = command("recovery-launch").output().await.unwrap();
        assert!(
            !refused.status.success(),
            "a signed launch for the wrong exit must be refused"
        );
        let authorization = || {
            Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT launch_plan_digest, dispatch_key, booted_pid FROM module_static_native_launch_authorizations WHERE rollout_id = $1",
                [pending.rollout_id.into()],
            )
        };
        assert!(db.query_one_raw(authorization()).await.unwrap().is_none());
        write(launch(plan["drain_evidence_digest"].clone()));
        let refused = command("update-launch").output().await.unwrap();
        assert!(
            !refused.status.success(),
            "Recovery signature must not enter the Update launch channel"
        );
        assert!(db.query_one_raw(authorization()).await.unwrap().is_none());
        let before = load_rollout_state(db, false).await.unwrap();
        let handoff: Value = cli_json(command("recovery-launch").output().await.unwrap());
        assert_eq!(handoff["rollout_id"], json!(pending.rollout_id));
        assert_eq!(
            handoff["drain_evidence_digest"],
            plan["drain_evidence_digest"]
        );
        assert_eq!(
            handoff,
            cli_json::<Value>(command("recovery-launch").output().await.unwrap())
        );
        let row = db.query_one_raw(authorization()).await.unwrap().unwrap();
        assert_eq!(
            json!(row.try_get::<String>("", "launch_plan_digest").unwrap()),
            plan["launch_plan_digest"]
        );
        assert!(
            row.try_get::<Option<uuid::Uuid>>("", "dispatch_key")
                .unwrap()
                .is_none()
        );
        assert!(
            row.try_get::<Option<i64>>("", "booted_pid")
                .unwrap()
                .is_none()
        );
        assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
        emit_stock_evidence(format_args!(
            "PASS: signed Recovery launch bound to durable exit and retained artifact; no dispatch, boot, or cutover"
        ));
        let worker_plan = || {
            let mut command = self.cli_command("recovery-worker-plan");
            command
                .env("RUSTOK_INSTALL_RECOVERY_DRAIN_CONFIG", &plan_config)
                .args(["--rollout-id", &pending.rollout_id.to_string()]);
            command
        };
        let pending_plan = worker_plan().output().await.unwrap();
        assert!(
            !pending_plan.status.success(),
            "launch authorization is not a confirmed boot"
        );
        if let Some(agent) = std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_BOOT_AGENT") {
            let row = db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT idempotency_key FROM module_static_native_predecessor_drains WHERE rollout_id = $1",
                [pending.rollout_id.into()],
            )).await.unwrap().unwrap();
            let exit_key = row.try_get::<uuid::Uuid>("", "idempotency_key").unwrap();
            rustok_runtime::materialize_role(
                &proof.layout,
                rustok_runtime::RoleMaterializationRequest {
                    operation_id: pending.rollout_id,
                    role: "monolith".into(),
                    bundle_digest: pending.bundle_root_digest.clone(),
                    artifact_digest: artifact.clone(),
                },
            )
            .unwrap();
            let handoff_file = self.target.join("recovery-boot-handoff.json");
            let stopped_file = self.target.join("recovery-boot-stopped.json");
            let boot_file = self.target.join("recovery-boot-receipt.json");
            std::fs::write(&handoff_file, handoff.to_string()).unwrap();
            std::fs::write(&stopped_file, json!({
                "rollout_id": pending.rollout_id, "predecessor_rollout_id": incumbent.rollout_id,
                "node_id": node, "idempotency_key": exit_key, "evidence_digest": plan["drain_evidence_digest"]
            }).to_string()).unwrap();
            let config = self.target.join("recovery-boot-config.json");
            let worker_delivery = self.target.join("recovery-worker-delivery.json");
            let readiness = self.target.join("recovery-readiness.json");
            let traffic_delivery = self.target.join("recovery-traffic-delivery.json");
            let exercise_traffic =
                std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_LOCAL_TRAFFIC").is_some();
            let exercise_workers =
                std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_WORKERS").is_some();
            let bridge = std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_BRIDGE")
                .map(|_| RecoveryBridgeFixture::new(&self.target, fixture.port));
            assert!(
                !with_recovery_serving_cutover()
                    || (exercise_traffic && exercise_workers && bridge.is_some())
            );
            let drop_controller =
                std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_BRIDGE_DROP_CONTROLLER").is_some();
            assert!(!drop_controller || bridge.is_some());
            let mut relay = if drop_controller {
                let address = self
                    .controller_endpoint
                    .strip_prefix("https://")
                    .unwrap()
                    .parse()
                    .unwrap();
                Some(RecoveryControllerRelay::start(address).await)
            } else {
                None
            };
            let smtp_config = recovery_smtp_fixture(fixture);
            assert!(
                smtp_config.is_none() || exercise_workers,
                "SMTP readiness requires the worker phase"
            );
            let recovery_config_dir = smtp_config
                .as_ref()
                .map_or(fixture.config.path(), tempfile::TempDir::path);
            let mut settings = json!({
                "handoff_file": handoff_file, "signed_evidence_file": signed_launch,
                "stopped_receipt_file": stopped_file, "boot_receipt_file": boot_file,
                "loopback_port": fixture.port, "operations_release_id": ops,
                "environment": {
                    "DATABASE_URL": self.endpoint.as_str(), "RUSTOK_ENV": "browser-smoke",
                    "RUSTOK_CONFIG_DIR": recovery_config_dir,
                    "RUSTOK_JWT_KEYRING_FILE": fixture.config.path().join("jwt.json"),
                    "RUSTOK_MODULES_MANIFEST": &fixture.manifest
                }
            });
            if exercise_workers {
                settings["worker_handoff_file"] = json!(worker_delivery);
                settings["readiness_file"] = json!(readiness);
            }
            if exercise_traffic {
                assert!(
                    exercise_workers
                        && smtp_config.is_some()
                        && std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_TRAFFIC").is_some()
                );
                settings["traffic_handoff_file"] = json!(traffic_delivery);
            }
            if let Some(bridge) = &bridge {
                assert!(exercise_traffic);
                settings["ingress"] = json!({
                    "port": bridge.port, "request_file": bridge.request,
                    "handoff_file": bridge.handoff, "receipt_file": bridge.receipt,
                });
                if with_recovery_serving_cutover() {
                    settings["ingress"]["serving_handoff_file"] = json!(bridge.serving);
                }
                assert!(
                    TcpStream::connect(("127.0.0.1", bridge.port))
                        .await
                        .is_err()
                );
            }
            let agent_endpoint = relay
                .as_ref()
                .map_or(&self.controller_endpoint, |relay| &relay.endpoint);
            std::fs::write(&config, settings.to_string()).unwrap();
            let mut agent_command = Command::new(agent);
            agent_command
                .env_clear()
                .env("RUSTOK_ARTIFACT_NODE_AGENT_MODE", "native_recovery_boot")
                .env("RUSTOK_ARTIFACT_NODE_AGENT_RECOVERY_BOOT_CONFIG", config)
                .env(
                    "RUSTOK_ARTIFACT_NODE_AGENT_RECOVERY_LAUNCH_PUBLIC_KEY",
                    public_key(&signer),
                )
                .env("RUSTOK_INSTANCE_ROOT", &self.root)
                .env("RUSTOK_ARTIFACT_NODE_AGENT_NODE_ID", node)
                .env(
                    "RUSTOK_ARTIFACT_NODE_AGENT_CONTROLLER_ENDPOINT",
                    agent_endpoint,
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
                .kill_on_drop(true);
            // The deliberate controller-loss case expects a failed agent
            // exit. Settle the opaque obligation only after the registered
            // owner and its exact booted child have both stopped.
            let recovery_completion = fixture.database.require_external_completion();
            let agent = fixture.database.spawn_child(&mut agent_command).unwrap();
            let boot = tokio::time::timeout(Duration::from_secs(20), async {
                loop {
                    if boot_file.is_file() {
                        break serde_json::from_slice::<crate::ModuleStaticNativeLaunchBootReceipt>(
                            &std::fs::read(&boot_file).unwrap(),
                        ).unwrap();
                    }
                    assert!(
                        agent.try_wait().await.unwrap().is_none(),
                        "Recovery boot supervisor exited before acknowledgement"
                    );
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(boot.rollout_id, pending.rollout_id);
            assert_eq!(&boot.artifact_digest, artifact);
            let row = db.query_one_raw(authorization()).await.unwrap().unwrap();
            assert_eq!(
                row.try_get::<Option<i64>>("", "booted_pid").unwrap(),
                Some(i64::from(boot.process_id))
            );
            assert_eq!(
                row.try_get::<Option<uuid::Uuid>>("", "dispatch_key")
                    .unwrap(),
                Some(boot.dispatch_key)
            );
            assert!(std::path::Path::new(&format!("/proc/{}", boot.process_id)).is_dir());
            assert!(
                TcpStream::connect(("127.0.0.1", fixture.port))
                    .await
                    .is_err()
            );
            assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
            assert_eq!(
                rustok_core::migrations::observe_postgres_migration_journal(db)
                    .await
                    .unwrap(),
                journal
            );
            let workers: Value = cli_json(worker_plan().output().await.unwrap());
            assert_eq!(workers["boot"], json!(boot));
            let worker_key = SigningKey::from_bytes(&[104; 32]);
            let worker_config = self.target.join("recovery-workers-config.json");
            let write = |contract: &str, pid: u32| {
                let now = Utc::now();
                let expiry = workers["launch_expires_at"]
                    .as_str()
                    .unwrap()
                    .parse::<chrono::DateTime<Utc>>()
                    .unwrap()
                    .min(now + chrono::Duration::seconds(20));
                let mut boot = workers["boot"].clone();
                boot["process_id"] = json!(pid);
                let evidence = signed(
                    json!({
                        "contract": contract, "boot": boot,
                        "worker_plan_digest": workers["worker_plan_digest"], "actor_id": operator.actor_id,
                        "placement": placement, "target": target, "operations_release_id": ops,
                        "recovery_evidence_digest": file_digest(&maintained_backup),
                        "signer_key_digest": digest(worker_key.verifying_key().as_bytes()),
                        "issued_at": now, "expires_at": expiry,
                    }),
                    &worker_key,
                );
                std::fs::write(
                    &worker_config,
                    json!({
                        "controller_endpoint": self.controller_endpoint, "workers": evidence,
                        "recovery_evidence": maintained_backup, "tools": self.tools,
                    })
                    .to_string(),
                )
                .unwrap();
            };
            let authorize_workers = |action: &str| {
                let mut cmd = self.cli_command(action);
                cmd.env("RUSTOK_INSTALL_RECOVERY_WORKERS_CONFIG", &worker_config)
                    .env(
                        "RUSTOK_INSTALL_RECOVERY_WORKERS_SUPERVISOR_PUBLIC_KEY",
                        public_key(&worker_key),
                    )
                    .env("RUSTOK_INSTALL_UPDATE_WORKERS_CONFIG", &worker_config)
                    .env(
                        "RUSTOK_INSTALL_WORKERS_SUPERVISOR_PUBLIC_KEY",
                        public_key(&worker_key),
                    );
                cmd
            };
            let worker_row = || {
                Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT plan_digest, admission_key, consumed_at FROM module_static_native_worker_admissions WHERE rollout_id = $1",
                    [pending.rollout_id.into()],
                )
            };
            write("rustok.core_recovery_workers", boot.process_id + 1);
            assert!(
                !authorize_workers("recovery-workers")
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            write("rustok.core_update_workers", boot.process_id);
            assert!(
                !authorize_workers("recovery-workers")
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            assert!(
                !authorize_workers("update-workers")
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            write("rustok.core_recovery_workers", boot.process_id);
            assert!(
                !authorize_workers("update-workers")
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            assert!(db.query_one_raw(worker_row()).await.unwrap().is_none());

            let handoff: Value = cli_json(
                authorize_workers("recovery-workers")
                    .output()
                    .await
                    .unwrap(),
            );
            assert_eq!(handoff["rollout_id"], json!(boot.rollout_id));
            assert_eq!(handoff["admission"]["process_id"], json!(boot.process_id));
            assert_eq!(
                handoff["admission"]["launch_dispatch"],
                json!(boot.dispatch_key)
            );
            assert_eq!(
                handoff,
                cli_json::<Value>(
                    authorize_workers("recovery-workers")
                        .output()
                        .await
                        .unwrap()
                )
            );
            let update_attempt = crate::consume_native_worker_admission(
                db,
                crate::ModuleStaticNativeWorkerConsumeCommand {
                    boot: boot.clone(),
                    admission_key: serde_json::from_value(
                        handoff["admission"]["admission_key"].clone(),
                    )
                    .unwrap(),
                    worker_evidence_digest: serde_json::from_value(
                        handoff["admission"]["worker_evidence_digest"].clone(),
                    )
                    .unwrap(),
                },
                |_| panic!("Update must not match a Recovery worker grant"),
            )
            .await;
            assert!(update_attempt.is_err());
            let row = db.query_one_raw(worker_row()).await.unwrap().unwrap();
            assert_eq!(
                json!(row.try_get::<String>("", "plan_digest").unwrap()),
                workers["worker_plan_digest"]
            );
            assert_eq!(
                json!(row.try_get::<uuid::Uuid>("", "admission_key").unwrap()),
                handoff["admission"]["admission_key"]
            );
            assert!(
                row.try_get::<Option<chrono::DateTime<Utc>>>("", "consumed_at")
                    .unwrap()
                    .is_none()
            );
            assert!(
                TcpStream::connect(("127.0.0.1", fixture.port))
                    .await
                    .is_err()
            );
            assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
            assert_eq!(
                rustok_core::migrations::observe_postgres_migration_journal(db)
                    .await
                    .unwrap(),
                journal
            );
            emit_stock_evidence(format_args!(
                "PASS: separately signed Recovery worker admission binds the retained PID; wrong PID and Update evidence refused; no start or cutover"
            ));
            if exercise_workers {
                // Deliver only after verifying that authorization alone
                // leaves both the durable worker receipt and listener closed.
                let temp = worker_delivery.with_extension("tmp");
                std::fs::write(&temp, handoff.to_string()).unwrap();
                std::fs::rename(temp, &worker_delivery).unwrap();
                let observation = tokio::time::timeout(Duration::from_secs(35), async {
                    loop {
                        if readiness.is_file() {
                            break serde_json::from_slice::<
                                crate::ModuleStaticNativeReadinessObservation,
                            >(
                                &std::fs::read(&readiness).unwrap()
                            )
                            .unwrap();
                        }
                        assert!(
                            agent.try_wait().await.unwrap().is_none(),
                            "Recovery agent exited before diagnostic evidence"
                        );
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                })
                .await
                .unwrap();
                assert_eq!(observation.boot, boot);
                assert_eq!(observation.loopback_port, fixture.port);
                assert_eq!(
                    json!(observation.worker_admission_key),
                    handoff["admission"]["admission_key"]
                );
                assert!(matches!(
                    observation.status,
                    ModuleStaticNativeReadinessStatus::Ok
                        | ModuleStaticNativeReadinessStatus::Degraded
                ));
                if smtp_config.is_some() {
                    assert_eq!(
                        observation.status,
                        ModuleStaticNativeReadinessStatus::Ok,
                        "Recovery must probe the live fixture SMTP relay"
                    );
                }
                let http = reqwest::Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(2))
                    .build()
                    .unwrap();
                let base = format!("http://127.0.0.1:{}", fixture.port);
                let response = http.get(format!("{base}/health")).send().await.unwrap();
                assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
                for path in ["/api/graphql", "/api/auth/login"] {
                    let response = http
                        .post(format!("{base}{path}"))
                        .json(&json!({}))
                        .send()
                        .await
                        .unwrap();
                    assert_eq!(
                        response.status(),
                        reqwest::StatusCode::SERVICE_UNAVAILABLE,
                        "{path} is a traffic-gated route"
                    );
                }
                let row = db.query_one_raw(worker_row()).await.unwrap().unwrap();
                let consumed_at = row
                    .try_get::<Option<chrono::DateTime<Utc>>>("", "consumed_at")
                    .unwrap()
                    .unwrap();
                assert!(consumed_at <= observation.checked_at);
                let replay = crate::consume_native_recovery_worker_admission(
                    db,
                    crate::ModuleStaticNativeWorkerConsumeCommand {
                        boot: boot.clone(),
                        admission_key: observation.worker_admission_key,
                        worker_evidence_digest: serde_json::from_value(
                            handoff["admission"]["worker_evidence_digest"].clone(),
                        )
                        .unwrap(),
                    },
                    |_| panic!("Recovery can consume a worker grant only once"),
                )
                .await;
                assert!(replay.is_err());
                assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
                assert_eq!(
                    rustok_core::migrations::observe_postgres_migration_journal(db)
                        .await
                        .unwrap(),
                    journal
                );
                emit_stock_evidence(format_args!(
                    "PASS: retained native PID consumed Recovery worker admission once and reported {:?} diagnostics; business routes returned 503; journal and rollout unchanged",
                    observation.status
                ));
                if std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_TRAFFIC").is_some() {
                    let grant = self
                        .verify_recovery_traffic_cli(
                            db,
                            fixture,
                            operator,
                            &readiness,
                            &observation,
                        )
                        .await;
                    if exercise_traffic {
                        self.verify_recovery_traffic_window(
                            db,
                            fixture,
                            operator,
                            &traffic_delivery,
                            &grant,
                            bridge.as_ref(),
                            relay.as_mut(),
                            probe,
                        )
                        .await;
                    }
                    if with_recovery_serving_cutover() {
                        assert_eq!(
                            load_rollout_state(db, false).await.unwrap().converged_id(),
                            Some(pending.rollout_id)
                        );
                        assert_eq!(
                            load_release_state(db, false)
                                .await
                                .unwrap()
                                .active_release_id,
                            Some(pending.distribution_release_id)
                        );
                    } else {
                        assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
                    }
                    assert_eq!(
                        rustok_core::migrations::observe_postgres_migration_journal(db)
                            .await
                            .unwrap(),
                        journal
                    );
                }
            }
            if !drop_controller {
                assert!(agent.try_wait().await.unwrap().is_none());
                let agent_pid = agent.id().await.unwrap().to_string();
                let mut signal = Command::new("/bin/kill");
                signal
                    .args(["-TERM", &agent_pid])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let signal = fixture.database.spawn_child(&mut signal).unwrap();
                assert!(
                    tokio::time::timeout(Duration::from_secs(5), signal.wait())
                        .await
                        .unwrap()
                        .unwrap()
                        .success()
                );
            }
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(18), agent.wait())
                    .await
                    .unwrap()
                    .unwrap()
                    .success(),
                !drop_controller
            );
            assert!(!std::path::Path::new(&format!("/proc/{}", boot.process_id)).exists());
            assert!(
                TcpStream::connect(("127.0.0.1", fixture.port))
                    .await
                    .is_err()
            );
            recovery_completion.confirm();
            emit_stock_evidence(format_args!(
                "PASS: agent booted and acknowledged the exact retained native PID with no listener, workers or cutover before worker delivery"
            ));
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
            std::fs::write(
                &config,
                json!({
                    "controller_endpoint": self.controller_endpoint, "tools": self.tools,
                    "placement": placement, "target": target,
                    "observation_file": observation_file, "traffic_file": attestation,
                })
                .to_string(),
            )
            .unwrap();
        };
        let command = |action: &str| {
            let mut command = self.cli_command(action);
            command
                .env("RUSTOK_INSTALL_RECOVERY_TRAFFIC_CONFIG", &config)
                .env(
                    "RUSTOK_INSTALL_RECOVERY_TRAFFIC_SUPERVISOR_PUBLIC_KEY",
                    &signer_key,
                )
                .env("RUSTOK_INSTALL_UPDATE_TRAFFIC_CONFIG", &config)
                .env("RUSTOK_INSTALL_TRAFFIC_SUPERVISOR_PUBLIC_KEY", &signer_key);
            command
        };
        for file in [&degraded_file, &stale_file] {
            configure(file);
            assert!(
                !command("recovery-traffic-plan")
                    .output()
                    .await
                    .unwrap()
                    .status
                    .success()
            );
        }
        configure(readiness);
        assert!(
            !command("update-traffic-plan")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let plan: Value = cli_json(command("recovery-traffic-plan").output().await.unwrap());
        assert_eq!(plan["observation"], json!(observation));
        let write = |contract: &str, allow_degraded: bool| {
            let now = Utc::now();
            let approval = signed(
                json!({
                    "contract": contract, "observation": observation,
                    "traffic_plan_digest": plan["traffic_plan_digest"], "actor_id": operator.actor_id,
                    "placement": placement, "target": target, "operations_release_id": operations,
                    "allow_degraded": allow_degraded,
                    "signer_key_digest": digest(signer.verifying_key().as_bytes()),
                    "issued_at": now, "expires_at": now + chrono::Duration::seconds(9),
                }),
                &signer,
            );
            std::fs::write(&attestation, approval.to_string()).unwrap();
        };
        let row = || {
            Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT idempotency_key, consumed_at FROM module_static_native_traffic_authorizations WHERE rollout_id = $1",
                [observation.boot.rollout_id.into()],
            )
        };
        write("rustok.core_update_traffic", false);
        assert!(
            !command("recovery-traffic")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        write("rustok.core_recovery_traffic", true);
        assert!(
            !command("recovery-traffic")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        write("rustok.core_recovery_traffic", false);
        assert!(
            !command("update-traffic")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        assert!(db.query_one_raw(row()).await.unwrap().is_none());

        let grant: crate::ModuleStaticNativeTrafficHandoff =
            cli_json(command("recovery-traffic").output().await.unwrap());
        assert_eq!(&grant.observation, observation);
        assert_eq!(
            grant,
            cli_json(command("recovery-traffic").output().await.unwrap())
        );
        let update = crate::consume_native_traffic(
            db,
            &crate::ModuleStaticNativeTrafficCommand {
                boot: observation.boot.clone(),
                worker_admission_key: observation.worker_admission_key,
                decision_key: grant.decision_key,
                attestation_digest: grant.attestation_digest.clone(),
                loopback_port: observation.loopback_port,
            },
        )
        .await;
        assert!(update.is_err());
        let stored = db.query_one_raw(row()).await.unwrap().unwrap();
        assert_eq!(
            stored.try_get::<uuid::Uuid>("", "idempotency_key").unwrap(),
            grant.decision_key
        );
        assert!(
            stored
                .try_get::<Option<chrono::DateTime<Utc>>>("", "consumed_at")
                .unwrap()
                .is_none()
        );

        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let response = http
            .post(format!("http://127.0.0.1:{}/api/graphql", fixture.port))
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        emit_stock_evidence(format_args!(
            "PASS: separate Recovery traffic grant recorded for the healthy retained PID, expired and degraded samples denied, Update refused, routes still closed"
        ));
        grant
    }

    async fn verify_recovery_traffic_window(
        &self,
        db: &DatabaseConnection,
        fixture: &SuccessorBootFixture,
        operator: &ModuleCommandContext,
        delivery: &Path,
        grant: &crate::ModuleStaticNativeTrafficHandoff,
        bridge: Option<&RecoveryBridgeFixture>,
        relay: Option<&mut RecoveryControllerRelay>,
        probe: &release_migration::RetainedPredecessorProbe,
    ) {
        let ingress = (bridge.is_some()
            || std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_INGRESS").is_some())
        .then(|| {
            let port = bridge.map_or_else(
                || {
                    std::net::TcpListener::bind("127.0.0.1:0")
                        .unwrap()
                        .local_addr()
                        .unwrap()
                        .port()
                },
                |bridge| bridge.port,
            );
            crate::ModuleStaticNativeIngressRequest {
                traffic: crate::ModuleStaticNativeTrafficCommand {
                    boot: grant.observation.boot.clone(),
                    worker_admission_key: grant.observation.worker_admission_key,
                    decision_key: grant.decision_key,
                    attestation_digest: grant.attestation_digest.clone(),
                    loopback_port: grant.observation.loopback_port,
                },
                ingress_port: port,
                traffic_expires_at: grant.expires_at,
            }
        });
        if let Some(request) = &ingress {
            self.verify_recovery_ingress_cli(db, operator, request, false, bridge)
                .await;
        }
        let temp = delivery.with_extension("tmp");
        std::fs::write(&temp, serde_json::to_vec(grant).unwrap()).unwrap();
        std::fs::rename(temp, delivery).unwrap();

        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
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
        })
        .await
        .unwrap();
        assert!(Utc::now() < grant.expires_at);
        // Use existing persisted credentials through the real business routes,
        // not just readiness or a programmatic admission flag.
        release_migration::verify_account(fixture, fixture.port).await;
        if let Some(request) = &ingress {
            self.verify_recovery_ingress_cli(db, operator, request, true, bridge)
                .await;
        }

        if let Some(bridge) = bridge {
            if with_recovery_serving_cutover() {
                self.verify_recovery_serving_cutover(
                    db, fixture, operator, bridge, grant, relay, probe,
                )
                .await;
                return;
            }
            release_migration::verify_account(fixture, bridge.port).await;
            assert!(Utc::now() < grant.expires_at);
            if let Some(relay) = relay {
                assert!(
                    grant.expires_at - Utc::now() > chrono::Duration::seconds(2),
                    "fixture needs enough time to distinguish controller loss from deadline expiry"
                );
                relay.disconnect().await;
                tokio::time::timeout(Duration::from_secs(2), async {
                    loop {
                        if TcpStream::connect(("127.0.0.1", bridge.port))
                            .await
                            .is_err()
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                })
                .await
                .unwrap();
                assert!(
                    Utc::now() < grant.expires_at,
                    "controller loss must close the listener before total expiry"
                );
                emit_stock_evidence(format_args!(
                    "PASS: Recovery loopback bridge served persisted accounts and withdrew on lost controller connection before expiry"
                ));
                return;
            }
        }

        let row = db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "SELECT consumed_at FROM module_static_native_traffic_authorizations WHERE rollout_id = $1 AND idempotency_key = $2",
            [grant.observation.boot.rollout_id.into(), grant.decision_key.into()],
        )).await.unwrap().unwrap();
        let consumed_at = row
            .try_get::<Option<chrono::DateTime<Utc>>>("", "consumed_at")
            .unwrap()
            .unwrap();
        assert!(consumed_at < grant.expires_at);
        let command = crate::ModuleStaticNativeTrafficCommand {
            boot: grant.observation.boot.clone(),
            worker_admission_key: grant.observation.worker_admission_key,
            decision_key: grant.decision_key,
            attestation_digest: grant.attestation_digest.clone(),
            loopback_port: grant.observation.loopback_port,
        };
        assert!(
            crate::consume_native_recovery_traffic(db, &command)
                .await
                .is_err()
        );

        if let Ok(remaining) = (grant.expires_at - Utc::now()).to_std() {
            tokio::time::sleep(remaining).await;
        }
        if let Some(bridge) = bridge {
            assert!(
                TcpStream::connect(("127.0.0.1", bridge.port))
                    .await
                    .is_err()
            );
            emit_stock_evidence(format_args!(
                "PASS: Recovery loopback bridge served persisted accounts and withdrew by its original deadline"
            ));
            if std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_CUTOVER").is_some() {
                let config = self.target.join("recovery-cutover-config.json");
                for action in ["recovery-cutover-plan", "recovery-cutover-check"] {
                    let result = self
                        .cli_command(action)
                        .env("RUSTOK_INSTALL_RECOVERY_CUTOVER_CONFIG", &config)
                        .env(
                            "RUSTOK_INSTALL_RECOVERY_CUTOVER_PUBLIC_KEY",
                            public_key(&SigningKey::from_bytes(&[111; 32])),
                        )
                        .output()
                        .await
                        .unwrap();
                    assert!(
                        !result.status.success(),
                        "expired Recovery preflight succeeded: {action}"
                    );
                }
            }
        }
        assert_eq!(
            http.get(&normal_health).send().await.unwrap().status(),
            reqwest::StatusCode::SERVICE_UNAVAILABLE
        );
        let gql = http
            .post(format!("{base}/api/graphql"))
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(gql.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        if let Some(request) = &ingress {
            self.verify_recovery_ingress_cli(db, operator, request, false, bridge)
                .await;
        }
        let diagnostic = http
            .get(format!("{base}/health/ready"))
            .send()
            .await
            .unwrap();
        assert_eq!(diagnostic.status(), reqwest::StatusCode::OK);
        let body = diagnostic.json::<Value>().await.unwrap();
        let fields = body.as_object().expect("readiness should be an object");
        assert_eq!(fields.get("status"), Some(&json!("ok")));
        assert!(
            fields.iter().all(|(name, value)| match name.as_str() {
                "status" => true,
                "checks" | "degraded_reasons" | "modules" =>
                    value.as_array().is_some_and(Vec::is_empty),
                _ => false,
            }),
            "readiness must not expose private diagnostics"
        );
        assert!(
            crate::revalidate_native_recovery_traffic(db, &command)
                .await
                .is_err()
        );
        assert!(PathBuf::from(format!("/proc/{}", grant.observation.boot.process_id)).is_dir());
        emit_stock_evidence(format_args!(
            "PASS: exact retained native PID consumed one loopback traffic grant, served existing accounts, and closed business routes by expiry while diagnostics stayed ok"
        ));
    }

    async fn verify_recovery_ingress_cli(
        &self,
        db: &DatabaseConnection,
        operator: &ModuleCommandContext,
        request: &crate::ModuleStaticNativeIngressRequest,
        live: bool,
        bridge: Option<&RecoveryBridgeFixture>,
    ) {
        use crate::{
            ModuleStaticDistributionAgentPort, ModuleStaticNativeIngressClaimCommand,
            ModuleStaticNativeIngressObservation, ModuleStaticNativeIngressObservationCommand,
            SeaOrmModuleStaticDistributionAgentService,
        };
        let executor = SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
            db.clone(),
            crate::ControlPlaneInfrastructure::default(),
        );
        let config = self.target.join("recovery-ingress-config.json");
        let request_file = self.target.join("recovery-ingress-request.json");
        let evidence_file = self.target.join("recovery-ingress-approval.json");
        let signer = SigningKey::from_bytes(&[106; 32]);
        let key = public_key(&signer);
        let placement = &self.launch["payload"]["placement"];
        let target = &self.launch["payload"]["target"];
        let operations = &self.launch["payload"]["operations_release_id"];
        std::fs::write(
            &config,
            json!({
                "controller_endpoint": self.controller_endpoint, "tools": self.tools,
                "placement": placement, "target": target,
                "request_file": request_file, "ingress_file": evidence_file,
            })
            .to_string(),
        )
        .unwrap();
        let write_request = |req: &crate::ModuleStaticNativeIngressRequest| {
            std::fs::write(&request_file, serde_json::to_vec(req).unwrap()).unwrap();
        };
        write_request(request);
        let command = |action: &str| {
            let mut command = self.cli_command(action);
            command
                .env("RUSTOK_INSTALL_RECOVERY_INGRESS_CONFIG", &config)
                .env(
                    "RUSTOK_INSTALL_RECOVERY_INGRESS_SUPERVISOR_PUBLIC_KEY",
                    &key,
                )
                .env("RUSTOK_INSTALL_UPDATE_INGRESS_CONFIG", &config)
                .env("RUSTOK_INSTALL_INGRESS_SUPERVISOR_PUBLIC_KEY", &key);
            command
        };
        let refused = |action: &str| {
            let mut call = command(action);
            async move { call.output().await }
        };
        let row = || {
            Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT publication_key, dispatch_key, expires_at FROM module_static_native_ingress_authorizations WHERE rollout_id = $1",
                [request.traffic.boot.rollout_id.into()],
            )
        };
        if !live {
            assert!(
                !refused("recovery-ingress-plan")
                    .await
                    .unwrap()
                    .status
                    .success()
            );
            if evidence_file.is_file() {
                assert!(!refused("recovery-ingress").await.unwrap().status.success());
                let stored = db.query_one_raw(row()).await.unwrap().unwrap();
                let claim = ModuleStaticNativeIngressClaimCommand {
                    rollout_id: request.traffic.boot.rollout_id,
                    publication_key: stored.try_get("", "publication_key").unwrap(),
                    dispatch_key: stored.try_get("", "dispatch_key").unwrap(),
                    node_id: request.traffic.boot.node_id.clone(),
                    actor_id: recovery_ingress_executor(db, request.traffic.boot.rollout_id).await,
                };
                assert!(
                    executor
                        .claim_native_recovery_ingress(claim.clone())
                        .await
                        .unwrap()
                        .is_none()
                );
                let proof = db
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT observation_json FROM module_static_native_ingress_observations
                     WHERE rollout_id = $1 AND dispatch_key = $2",
                        [claim.rollout_id.into(), claim.dispatch_key.into()],
                    ))
                    .await
                    .unwrap()
                    .unwrap()
                    .try_get::<String>("", "observation_json")
                    .unwrap();
                assert!(
                    executor
                        .record_native_recovery_ingress(
                            ModuleStaticNativeIngressObservationCommand {
                                observation: serde_json::from_str(&proof).unwrap(),
                                node_id: claim.node_id,
                                actor_id: claim.actor_id,
                            }
                        )
                        .await
                        .is_err()
                );
            }
            return;
        }
        assert!(
            !refused("update-ingress-plan")
                .await
                .unwrap()
                .status
                .success()
        );
        let mut wrong_expiry = request.clone();
        wrong_expiry.traffic_expires_at -= chrono::Duration::milliseconds(200);
        write_request(&wrong_expiry);
        assert!(
            !refused("recovery-ingress-plan")
                .await
                .unwrap()
                .status
                .success()
        );
        write_request(request);
        let plan: Value = cli_json(command("recovery-ingress-plan").output().await.unwrap());
        assert_eq!(plan["request"], json!(request));
        let write_evidence = |contract: &str, req: &crate::ModuleStaticNativeIngressRequest| {
            let now = Utc::now();
            let payload = json!({
                "contract": contract, "request": req,
                "ingress_plan_digest": plan["ingress_plan_digest"], "actor_id": operator.actor_id,
                "placement": placement, "target": target, "operations_release_id": operations,
                "signer_key_digest": digest(signer.verifying_key().as_bytes()),
                "issued_at": now, "expires_at": request.traffic_expires_at,
            });
            std::fs::write(&evidence_file, signed(payload, &signer).to_string()).unwrap();
        };
        write_evidence("rustok.core_update_ingress", request);
        assert!(!refused("recovery-ingress").await.unwrap().status.success());
        let mut wrong_port = request.clone();
        wrong_port.ingress_port = if request.ingress_port == u16::MAX {
            u16::MAX - 1
        } else {
            request.ingress_port + 1
        };
        write_evidence("rustok.core_recovery_ingress", &wrong_port);
        assert!(!refused("recovery-ingress").await.unwrap().status.success());
        write_evidence("rustok.core_recovery_ingress", request);
        assert!(!refused("update-ingress").await.unwrap().status.success());
        assert!(db.query_one_raw(row()).await.unwrap().is_none());

        let grant: crate::ModuleStaticNativeIngressHandoff =
            cli_json(command("recovery-ingress").output().await.unwrap());
        assert_eq!(&grant.request, request);
        assert_eq!(
            grant.expires_at.timestamp_micros(),
            request.traffic_expires_at.timestamp_micros()
        );
        assert_eq!(
            grant,
            cli_json(command("recovery-ingress").output().await.unwrap())
        );
        if let Some(bridge) = bridge {
            assert_eq!(
                bridge
                    .read::<crate::ModuleStaticNativeIngressRequest>(&bridge.request)
                    .await,
                *request
            );
            assert!(
                TcpStream::connect(("127.0.0.1", bridge.port))
                    .await
                    .is_err()
            );
            let delivery = bridge.handoff.with_extension("tmp");
            std::fs::write(&delivery, serde_json::to_vec(&grant).unwrap()).unwrap();
            std::fs::rename(delivery, &bridge.handoff).unwrap();
            let receipt: crate::ModuleStaticNativeIngressObservationReceipt =
                bridge.read(&bridge.receipt).await;
            assert_eq!(receipt.publication_key, grant.publication_key);
            assert_eq!(receipt.valid_until, grant.expires_at);
            let gate = super::super::SeaOrmModuleStaticDistributionRolloutService {
                db: db.clone(),
                authorizer: super::TestNativeMaintenanceGate,
                topology: (),
                infrastructure: crate::ControlPlaneInfrastructure::default(),
            };
            assert!(
                gate.inspect_native_serving_plan(&receipt, &request.traffic.boot.node_id)
                    .await
                    .is_err()
            );
            if std::env::var_os("RUSTOK_NATIVE_STOCK_RECOVERY_CUTOVER").is_some() {
                self.verify_recovery_cutover_preflight(
                    db,
                    operator,
                    &bridge.receipt,
                    &receipt,
                    request,
                )
                .await;
            }
            return;
        }
        let actor = recovery_ingress_executor(db, request.traffic.boot.rollout_id).await;
        let claim = ModuleStaticNativeIngressClaimCommand {
            rollout_id: request.traffic.boot.rollout_id,
            publication_key: grant.publication_key,
            dispatch_key: uuid::Uuid::new_v4(),
            node_id: request.traffic.boot.node_id.clone(),
            actor_id: actor,
        };
        let observation = ModuleStaticNativeIngressObservationCommand {
            actor_id: actor,
            node_id: claim.node_id.clone(),
            observation: ModuleStaticNativeIngressObservation {
                rollout_id: claim.rollout_id,
                publication_key: claim.publication_key,
                dispatch_key: claim.dispatch_key,
                process_id: request.traffic.boot.process_id,
                ingress_port: request.ingress_port,
                backend_port: request.traffic.loopback_port,
                checked_at: Utc::now(),
                serving_body_digest: digest(b"fixture serving measurement"),
                readiness_body_digest: digest(b"fixture readiness measurement"),
                readiness_status: ModuleStaticNativeReadinessStatus::Ok,
            },
        };
        assert!(
            executor
                .record_native_recovery_ingress(observation.clone())
                .await
                .is_err()
        );
        assert!(
            executor
                .claim_native_ingress(claim.clone())
                .await
                .unwrap()
                .is_none()
        );
        let mut wrong_actor = claim.clone();
        wrong_actor.actor_id = uuid::Uuid::new_v4();
        assert!(
            executor
                .claim_native_recovery_ingress(wrong_actor)
                .await
                .unwrap()
                .is_none()
        );
        let mut wrong_node = claim.clone();
        wrong_node.node_id.push_str("-other");
        assert!(
            executor
                .claim_native_recovery_ingress(wrong_node)
                .await
                .unwrap()
                .is_none()
        );
        let work = executor
            .claim_native_recovery_ingress(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(work.boot, request.traffic.boot);
        assert_eq!(work.ingress_port, request.ingress_port);
        assert_eq!(work.backend_port, request.traffic.loopback_port);
        assert_eq!(work.expires_at, grant.expires_at);
        let replay = executor
            .claim_native_recovery_ingress(claim.clone())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(replay.dispatch_key, work.dispatch_key);
        assert_eq!(replay.expires_at, work.expires_at);
        let mut second_dispatch = claim.clone();
        second_dispatch.dispatch_key = uuid::Uuid::new_v4();
        assert!(
            executor
                .claim_native_recovery_ingress(second_dispatch)
                .await
                .unwrap()
                .is_none()
        );

        // Synthetic wire observations exercise only the owner contract. No bridge is opened.
        let mut observation = observation;
        let tx = db.begin().await.unwrap();
        observation.observation.checked_at =
            super::super::rollout_lease_database_now(&tx).await.unwrap();
        tx.commit().await.unwrap();
        assert!(
            executor
                .record_native_ingress(observation.clone())
                .await
                .is_err()
        );
        let mut wrong_port = observation.clone();
        wrong_port.observation.ingress_port = (1..=u16::MAX)
            .find(|port| *port != request.ingress_port && *port != request.traffic.loopback_port)
            .unwrap();
        assert!(
            executor
                .record_native_recovery_ingress(wrong_port)
                .await
                .is_err()
        );
        let mut wrong_pid = observation.clone();
        wrong_pid.observation.process_id = wrong_pid.observation.process_id.wrapping_add(1);
        assert!(
            executor
                .record_native_recovery_ingress(wrong_pid)
                .await
                .is_err()
        );
        let mut degraded = observation.clone();
        degraded.observation.readiness_status = ModuleStaticNativeReadinessStatus::Degraded;
        assert!(
            executor
                .record_native_recovery_ingress(degraded)
                .await
                .is_err()
        );
        let receipt = executor
            .record_native_recovery_ingress(observation.clone())
            .await
            .unwrap();
        assert_eq!(receipt.valid_until, grant.expires_at);
        assert_eq!(
            receipt,
            executor
                .record_native_recovery_ingress(observation)
                .await
                .unwrap()
        );
        let gate = super::super::SeaOrmModuleStaticDistributionRolloutService {
            db: db.clone(),
            authorizer: super::TestNativeMaintenanceGate,
            topology: (),
            infrastructure: crate::ControlPlaneInfrastructure::default(),
        };
        assert!(
            gate.inspect_native_serving_plan(&receipt, &claim.node_id)
                .await
                .is_err()
        );

        let stored = db.query_one_raw(row()).await.unwrap().unwrap();
        assert_eq!(
            stored.try_get::<uuid::Uuid>("", "publication_key").unwrap(),
            grant.publication_key
        );
        assert_eq!(
            stored.try_get::<uuid::Uuid>("", "dispatch_key").unwrap(),
            claim.dispatch_key
        );
        assert_eq!(
            stored
                .try_get::<chrono::DateTime<Utc>>("", "expires_at")
                .unwrap(),
            grant.expires_at
        );
        assert!(
            TcpStream::connect(("127.0.0.1", request.ingress_port))
                .await
                .is_err()
        );
        emit_stock_evidence(format_args!(
            "PASS: Recovery ingress authorized and dispatched only to the exact executor; observation stays within the original deadline; no listener"
        ));
    }

    async fn verify_recovery_serving_cutover(
        &self,
        db: &DatabaseConnection,
        fixture: &SuccessorBootFixture,
        operator: &ModuleCommandContext,
        bridge: &RecoveryBridgeFixture,
        grant: &crate::ModuleStaticNativeTrafficHandoff,
        relay: Option<&mut RecoveryControllerRelay>,
        probe: &release_migration::RetainedPredecessorProbe,
    ) {
        let boot = &grant.observation.boot;
        let receipt: crate::ModuleStaticNativeIngressObservationReceipt =
            bridge.read(&bridge.receipt).await;
        let serving_key = SigningKey::from_bytes(&[113; 32]);
        let key = public_key(&serving_key);
        let cfg = self.target.join("recovery-serving-config.json");
        let approval = self.target.join("recovery-serving-approval.json");
        let placement = &self.launch["payload"]["placement"];
        let target = &self.launch["payload"]["target"];
        let ops = &self.launch["payload"]["operations_release_id"];
        let before = load_rollout_state(db, false).await.unwrap();
        let release_before = load_release_state(db, false).await.unwrap();
        std::fs::write(&cfg, json!({"controller_endpoint":self.controller_endpoint,"placement":placement,"target":target,"tools":self.tools,"node_id":boot.node_id,"receipt_file":bridge.receipt,"serving_file":approval}).to_string()).unwrap();
        let command = |action: &str| {
            let mut call = self.cli_command(action);
            call.env("RUSTOK_INSTALL_RECOVERY_SERVING_CONFIG", &cfg)
                .env(
                    "RUSTOK_INSTALL_RECOVERY_SERVING_SUPERVISOR_PUBLIC_KEY",
                    &key,
                );
            call
        };
        let plan: crate::ModuleStaticNativeRecoveryCutoverPlan =
            cli_json(command("recovery-serving-plan").output().await.unwrap());
        assert_eq!(plan.boot, *boot);
        assert_eq!(plan.receipt, receipt);
        let payload = json!({"contract":"rustok.core_recovery_serving","receipt":receipt,"expected_cutover_plan_digest":plan.plan_digest,"node_id":boot.node_id,"actor_id":operator.actor_id,"placement":placement,"target":target,"operations_release_id":ops,"signer_key_digest":digest(serving_key.verifying_key().as_bytes()),"issued_at":Utc::now(),"authorized_until":Utc::now()+chrono::Duration::seconds(40)});
        let mut wrong = payload.clone();
        wrong["expected_cutover_plan_digest"] = json!(digest(b"wrong reviewed Recovery plan"));
        std::fs::write(&approval, signed(wrong, &serving_key).to_string()).unwrap();
        assert!(
            !command("recovery-serving")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        std::fs::write(&approval, signed(payload, &serving_key).to_string()).unwrap();
        let handoff: crate::ModuleStaticNativeServingHandoff =
            cli_json(command("recovery-serving").output().await.unwrap());
        assert_eq!(handoff.receipt, receipt);
        assert_eq!(
            handoff,
            cli_json(command("recovery-serving").output().await.unwrap())
        );
        assert_eq!(load_rollout_state(db, false).await.unwrap(), before);
        assert_eq!(load_release_state(db, false).await.unwrap(), release_before);
        let temp = bridge.serving.with_extension("tmp");
        std::fs::write(&temp, serde_json::to_vec(&handoff).unwrap()).unwrap();
        std::fs::rename(temp, &bridge.serving).unwrap();

        let activation_key = SigningKey::from_bytes(&[114; 32]);
        let activation_public = public_key(&activation_key);
        let cfg = self.target.join("recovery-activation-config.json");
        let approval = self.target.join("recovery-activation-approval.json");
        std::fs::write(&cfg,json!({"controller_endpoint":self.controller_endpoint,"placement":placement,"target":target,"tools":self.tools,"node_id":boot.node_id,"rollout_id":boot.rollout_id,"lease_key":handoff.lease_key,"activation_file":approval}).to_string()).unwrap();
        let activate = |action: &str| {
            let mut call = self.cli_command(action);
            call.env("RUSTOK_INSTALL_RECOVERY_ACTIVATION_CONFIG", &cfg)
                .env(
                    "RUSTOK_INSTALL_RECOVERY_ACTIVATION_SUPERVISOR_PUBLIC_KEY",
                    &activation_public,
                );
            call
        };
        let plan: Value = tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let output = activate("recovery-activate-plan").output().await.unwrap();
                if output.status.success() {
                    break cli_json(output);
                }
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        })
        .await
        .expect("Recovery supervisor did not adopt and renew the exact serving offer");
        let lease: ModuleStaticNativeServingLease =
            serde_json::from_value(plan["lease"].clone()).unwrap();
        assert_eq!(lease.bridge.boot, *boot);
        assert_eq!(lease.bridge.ingress_port, bridge.port);
        assert_eq!(lease.lease_key, handoff.lease_key);
        assert!(lease.generation >= 2);
        let payload = json!({"contract":"rustok.core_recovery_activation","rollout_id":boot.rollout_id,"lease_key":lease.lease_key,"expected_generation":lease.generation,"observation_digest":plan["observation_digest"],"artifact_digest":boot.artifact_digest,"node_id":boot.node_id,"actor_id":operator.actor_id,"placement":placement,"target":target,"operations_release_id":ops,"signer_key_digest":digest(activation_key.verifying_key().as_bytes()),"allow_degraded":false,"issued_at":Utc::now(),"expires_at":lease.expires_at});
        let mut wrong = payload.clone();
        wrong["allow_degraded"] = json!(true);
        std::fs::write(&approval, signed(wrong, &activation_key).to_string()).unwrap();
        assert!(
            !activate("recovery-activate")
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        std::fs::write(&approval, signed(payload, &activation_key).to_string()).unwrap();
        let activated: ModuleStaticNativeActivationReceipt =
            cli_json(activate("recovery-activate").output().await.unwrap());
        assert!(activated.created);
        assert_eq!(activated.activation_generation, lease.generation);
        assert_eq!(
            cli_json::<ModuleStaticNativeActivationReceipt>(
                activate("recovery-activate").output().await.unwrap()
            ),
            ModuleStaticNativeActivationReceipt {
                created: false,
                ..activated
            }
        );
        assert_eq!(
            load_rollout_state(db, false).await.unwrap().converged_id(),
            Some(boot.rollout_id)
        );
        let retained = load_rollout(db, boot.rollout_id, false).await.unwrap();
        assert_eq!(
            load_release_state(db, false)
                .await
                .unwrap()
                .active_release_id,
            Some(retained.distribution_release_id)
        );
        assert_ne!(
            release_before.active_release_id,
            Some(retained.distribution_release_id)
        );

        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let business = format!("http://127.0.0.1:{}/health", bridge.port);
        let live = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                assert!(
                    http.get(&business)
                        .send()
                        .await
                        .unwrap()
                        .status()
                        .is_success(),
                    "Recovery ingress did not remain serving"
                );
                let live = crate::verify_native_recovery_serving_lease(
                    db,
                    boot,
                    fixture.port,
                    lease.lease_key,
                )
                .await
                .unwrap();
                assert_eq!(live.bridge.boot, *boot);
                if Utc::now() > grant.expires_at + chrono::Duration::milliseconds(100)
                    && live.generation > lease.generation
                {
                    break live;
                }
                tokio::time::sleep(Duration::from_millis(60)).await;
            }
        })
        .await
        .expect("Recovery must serve continuously on the same PID/port after the temporary cutoff");
        assert!(PathBuf::from(format!("/proc/{}", boot.process_id)).is_dir());
        assert!(
            crate::verify_native_serving_lease(db, boot, fixture.port, lease.lease_key)
                .await
                .is_err()
        );
        probe.verify_active_recovery(db, fixture, bridge.port).await;
        emit_stock_evidence(format_args!(
            "PASS: managed Recovery reselected the retained release, renewed across temporary expiry on the same PID/port, and read/wrote persisted data"
        ));
        if let Some(relay) = relay {
            // Wait for a fresh generation before severing the controller,
            // to distinguish loss from the ordinary lease deadline.
            let current = tokio::time::timeout(Duration::from_secs(7), async {
                loop {
                    let next = crate::verify_native_recovery_serving_lease(
                        db,
                        boot,
                        fixture.port,
                        lease.lease_key,
                    )
                    .await
                    .unwrap();
                    if next.generation > live.generation
                        && next.expires_at - Utc::now() > chrono::Duration::seconds(2)
                    {
                        break next;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap();
            relay.disconnect().await;
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    if TcpStream::connect(("127.0.0.1", bridge.port))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap();
            assert!(Utc::now() < current.expires_at);
            assert_eq!(
                load_rollout_state(db, false).await.unwrap().converged_id(),
                Some(boot.rollout_id)
            );
            emit_stock_evidence(format_args!(
                "PASS: activated Recovery withdrew ingress before its renewable deadline on controller loss; durable heads unchanged"
            ));
        }
    }

    async fn verify_recovery_cutover_preflight(
        &self,
        db: &DatabaseConnection,
        operator: &ModuleCommandContext,
        receipt_file: &Path,
        receipt: &crate::ModuleStaticNativeIngressObservationReceipt,
        request: &crate::ModuleStaticNativeIngressRequest,
    ) {
        let signer = SigningKey::from_bytes(&[111; 32]);
        let key = public_key(&signer);
        let config = self.target.join("recovery-cutover-config.json");
        let approval = self.target.join("recovery-cutover-approval.json");
        let placement = &self.launch["payload"]["placement"];
        let target = &self.launch["payload"]["target"];
        let ops = &self.launch["payload"]["operations_release_id"];
        let node = &request.traffic.boot.node_id;
        let heads = load_rollout_state(db, false).await.unwrap();
        let releases = load_release_state(db, false).await.unwrap();
        std::fs::write(
            &config,
            json!({
                "controller_endpoint": self.controller_endpoint, "placement": placement,
                "target": target, "tools": self.tools, "node_id": node,
                "receipt_file": receipt_file, "cutover_file": approval,
            })
            .to_string(),
        )
        .unwrap();
        let command = |action: &str, key: &str| {
            let mut call = self.cli_command(action);
            call.env("RUSTOK_INSTALL_RECOVERY_CUTOVER_CONFIG", &config)
                .env("RUSTOK_INSTALL_RECOVERY_CUTOVER_PUBLIC_KEY", key);
            call
        };
        let plan: crate::ModuleStaticNativeRecoveryCutoverPlan = cli_json(
            command("recovery-cutover-plan", &key)
                .output()
                .await
                .unwrap(),
        );
        assert_eq!(&plan.receipt, receipt);
        assert_eq!(plan.boot, request.traffic.boot);
        assert_eq!(plan.ingress_port, request.ingress_port);
        assert!(plan.valid_until <= request.traffic_expires_at);
        let payload = json!({
            "contract": "rustok.core_recovery_cutover",
            "plan_digest": plan.plan_digest, "actor_id": operator.actor_id, "node_id": node,
            "placement": placement, "target": target, "operations_release_id": ops,
            "signer_key_digest": digest(signer.verifying_key().as_bytes()),
            "issued_at": Utc::now(), "expires_at": plan.valid_until,
        });
        let write = |value: Value| {
            std::fs::write(&approval, signed(value, &signer).to_string()).unwrap();
        };
        write(payload.clone());
        let check: Value = cli_json(
            command("recovery-cutover-check", &key)
                .output()
                .await
                .unwrap(),
        );
        assert_eq!(check["plan"], json!(plan));
        assert_eq!(check["actor_id"], json!(operator.actor_id));
        assert_eq!(check["valid_until"], json!(plan.valid_until));

        let wrong_signer = public_key(&SigningKey::from_bytes(&[112; 32]));
        assert!(
            !command("recovery-cutover-check", &wrong_signer)
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let mut swapped = payload.clone();
        swapped["contract"] = json!("rustok.core_update_activation");
        write(swapped);
        assert!(
            !command("recovery-cutover-check", &key)
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let mut swapped = payload.clone();
        swapped["plan_digest"] = json!(digest(b"another Recovery plan"));
        write(swapped);
        assert!(
            !command("recovery-cutover-check", &key)
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        let mut widened = payload.clone();
        widened["expires_at"] = json!(plan.valid_until + chrono::Duration::milliseconds(100));
        write(widened);
        assert!(
            !command("recovery-cutover-check", &key)
                .output()
                .await
                .unwrap()
                .status
                .success()
        );
        write(payload);
        assert_eq!(load_rollout_state(db, false).await.unwrap(), heads);
        assert_eq!(load_release_state(db, false).await.unwrap(), releases);
        let serving = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM module_static_native_serving_leases WHERE rollout_id = $1",
                [receipt.rollout_id.into()],
            ))
            .await
            .unwrap();
        assert!(serving.is_none());
        emit_stock_evidence(format_args!(
            "PASS: independently signed Recovery cutover preflight bound live bridge evidence, actor and deadline without serving lease or release transition"
        ));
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
        // Renewal returns a fresh, shorter transport budget at settlement;
        // activation inspection returns the original durable issue time.
        // Match the exact persisted lease and observation, allowing only
        // that intentional clock-sample difference from the renewal reply.
        let tx = db.begin().await.unwrap();
        let stored =
            super::super::native_serving::load_serving_lease(&tx, rollout, renewed.lease_key)
                .await
                .unwrap()
                .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(plan["lease"], serde_json::to_value(&stored.lease).unwrap());
        assert_eq!(plan["executor_id"], json!(stored.executor_id));
        assert_eq!(
            plan["observation_digest"],
            json!(stored.last_observation_digest)
        );
        assert!(stored.lease.issued_at <= renewed.issued_at);
        assert!(stored.lease.remaining_window().is_some());
        assert!(renewed.remaining_window().is_some());
        assert_eq!(
            stored.lease,
            ModuleStaticNativeServingLease {
                issued_at: stored.lease.issued_at,
                ..renewed.clone()
            }
        );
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

async fn recovery_ingress_executor(db: &DatabaseConnection, rollout_id: uuid::Uuid) -> uuid::Uuid {
    db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT dispatch_actor_id FROM module_static_native_launch_authorizations WHERE rollout_id = $1",
        [rollout_id.into()],
    )).await.unwrap().unwrap().try_get("", "dispatch_actor_id").unwrap()
}

struct RecoveryBridgeFixture {
    port: u16,
    request: PathBuf,
    handoff: PathBuf,
    receipt: PathBuf,
    serving: PathBuf,
}

impl RecoveryBridgeFixture {
    fn new(root: &Path, backend_port: u16) -> Self {
        let first = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut port = first.local_addr().unwrap().port();
        if port == backend_port {
            port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
        }
        Self {
            port,
            request: root.join("recovery-bridge-request.json"),
            handoff: root.join("recovery-bridge-handoff.json"),
            receipt: root.join("recovery-bridge-receipt.json"),
            serving: root.join("recovery-bridge-serving.json"),
        }
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, path: &Path) -> T {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match std::fs::read(path) {
                    Ok(bytes) => return serde_json::from_slice(&bytes).unwrap(),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => panic!("bridge fixture exchange failed: {error}"),
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap()
    }
}

/// Tear down only the agent's mTLS cable; CLI and the owner keep running.
struct RecoveryControllerRelay {
    endpoint: String,
    task: tokio::task::JoinHandle<()>,
}

impl RecoveryControllerRelay {
    async fn start(upstream: std::net::SocketAddr) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("https://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    _ = connections.join_next(), if !connections.is_empty() => {}
                    client = listener.accept() => {
                        let (mut client, _) = client.unwrap();
                        connections.spawn(async move {
                            if let Ok(mut server) = TcpStream::connect(upstream).await
                                && let Err(error) = tokio::io::copy_bidirectional(&mut client, &mut server).await
                            {
                                tracing::debug!(%error, "Stock Recovery relay connection ended");
                            }
                        });
                    }
                }
            }
        });
        Self { endpoint, task }
    }

    async fn disconnect(&mut self) {
        self.task.abort();
        assert!(
            (&mut self.task)
                .await
                .is_err_and(|error| error.is_cancelled())
        );
    }
}

impl Drop for RecoveryControllerRelay {
    fn drop(&mut self) {
        self.task.abort();
    }
}
