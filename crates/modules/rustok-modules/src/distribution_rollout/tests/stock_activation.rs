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
