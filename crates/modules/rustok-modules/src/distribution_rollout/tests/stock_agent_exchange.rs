//! Signed operator exchanges for the real successor agent's local files.
use super::super::super::native_serving::load_serving_lease;
use super::*;
use crate::{
    ModuleStaticNativeIngressObservationReceipt, ModuleStaticNativeIngressRequest,
    ModuleStaticNativeLaunchBootReceipt, ModuleStaticNativeReadinessObservation,
    ModuleStaticNativeServingHandoff,
};
use sea_orm::TransactionTrait;

pub(super) struct AgentExchange {
    pub(super) port: u16,
    workers: PathBuf,
    observation: PathBuf,
    traffic: PathBuf,
    request: PathBuf,
    ingress: PathBuf,
    receipt: PathBuf,
    serving: PathBuf,
}

impl AgentExchange {
    pub(super) fn provision(fixture: &StockActivation, config: &mut Value) -> Self {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let files = Self {
            port: socket.local_addr().unwrap().port(),
            workers: fixture.target.join("workers-handoff.json"),
            observation: fixture.target.join("traffic-observation.json"),
            traffic: fixture.target.join("traffic-handoff.json"),
            request: fixture.target.join("ingress-request.json"),
            ingress: fixture.target.join("ingress-handoff.json"),
            receipt: fixture.target.join("ingress-receipt.json"),
            serving: fixture.target.join("serving-handoff.json"),
        };
        config["worker_handoff_file"] = json!(files.workers);
        config["traffic"] =
            json!({"observation_file": files.observation, "handoff_file": files.traffic});
        config["ingress"] = json!({
            "port": files.port,
            "request_file": files.request, "handoff_file": files.ingress,
            "receipt_file": files.receipt, "serving_handoff_file": files.serving,
        });
        files
    }

    pub(super) async fn activate_through_agent(
        &self,
        fixture: &StockActivation,
        db: &DatabaseConnection,
        operator: &ModuleCommandContext,
        recovery: &Path,
        boot: ModuleStaticNativeLaunchBootReceipt,
    ) {
        let rollout = boot.rollout_id;
        let port = boot.node_id.clone();
        let owner = crate::ModuleControlPlane::new(db.clone())
            .static_distribution_rollout(super::super::TestNativeMaintenanceGate, ());
        let worker_plan = owner.inspect_native_worker_plan(&boot).await.unwrap();
        let workers_signer = SigningKey::from_bytes(&[83; 32]);
        let now = Utc::now();
        let workers = fixture.sign_payload(
            operator,
            &workers_signer,
            "workers",
            json!({
                "boot": boot,
                "worker_plan_digest": worker_plan.plan_digest,
                "recovery_evidence_digest": fixture.launch["payload"]["recovery_evidence_digest"],
                "issued_at": now,
                "expires_at": now + chrono::Duration::seconds(20),
            }),
        );
        let workers: Value = fixture
            .admission_cli(
                "update-workers",
                "WORKERS",
                "WORKERS",
                &workers_signer,
                json!({
                    "controller_endpoint": fixture.controller_endpoint,
                    "tools": fixture.tools,
                    "workers": workers, "recovery_evidence": recovery,
                }),
            )
            .await;
        publish(&self.workers, &workers);
        let observation: ModuleStaticNativeReadinessObservation = read(&self.observation).await;
        assert_eq!(observation.boot, boot);
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let backend = format!("http://127.0.0.1:{}", observation.loopback_port);
        let entry = format!("http://127.0.0.1:{}", self.port);
        assert_eq!(
            http.get(format!("{backend}/health/ready"))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            http.get(format!("{backend}/health"))
                .send()
                .await
                .unwrap()
                .status(),
            503
        );
        assert!(TcpStream::connect(("127.0.0.1", self.port)).await.is_err());
        let traffic_proof = fixture.target.join("traffic-proof.json");
        let traffic_config = fixture.admission_config(json!({
            "observation_file": self.observation, "traffic_file": traffic_proof,
        }));
        let traffic_signer = SigningKey::from_bytes(&[84; 32]);
        let traffic_plan: Value = fixture
            .admission_cli(
                "update-traffic-plan",
                "TRAFFIC",
                "TRAFFIC",
                &traffic_signer,
                traffic_config.clone(),
            )
            .await;
        let now = Utc::now();
        let deadline = at_microseconds(now + chrono::Duration::seconds(10));
        let decision = fixture.sign_payload(operator, &traffic_signer, "traffic", json!({
            "observation": observation, "traffic_plan_digest": traffic_plan["traffic_plan_digest"],
            "allow_degraded": observation.status == ModuleStaticNativeReadinessStatus::Degraded,
            "issued_at": now, "expires_at": deadline,
        }));
        std::fs::write(&traffic_proof, decision.to_string()).unwrap();
        let traffic: Value = fixture
            .admission_cli(
                "update-traffic",
                "TRAFFIC",
                "TRAFFIC",
                &traffic_signer,
                traffic_config,
            )
            .await;
        publish(&self.traffic, &traffic);
        let request: ModuleStaticNativeIngressRequest = read(&self.request).await;
        assert_eq!(request.traffic.boot, boot);
        assert_eq!(request.ingress_port, self.port);
        assert!(
            TcpStream::connect(("127.0.0.1", self.port)).await.is_err(),
            "ingress opened without approval"
        );
        let ingress_proof = fixture.target.join("ingress-proof.json");
        let ingress_config = fixture.admission_config(json!({
            "request_file": self.request, "ingress_file": ingress_proof,
        }));
        let ingress_signer = SigningKey::from_bytes(&[85; 32]);
        let ingress_plan: Value = fixture
            .admission_cli(
                "update-ingress-plan",
                "INGRESS",
                "INGRESS",
                &ingress_signer,
                ingress_config.clone(),
            )
            .await;
        let decision = fixture.sign_payload(
            operator,
            &ingress_signer,
            "ingress",
            json!({
                "request": request, "ingress_plan_digest": ingress_plan["ingress_plan_digest"],
                "issued_at": Utc::now(), "expires_at": request.traffic_expires_at,
            }),
        );
        std::fs::write(&ingress_proof, decision.to_string()).unwrap();
        let ingress: Value = fixture
            .admission_cli(
                "update-ingress",
                "INGRESS",
                "INGRESS",
                &ingress_signer,
                ingress_config,
            )
            .await;
        publish(&self.ingress, &ingress);
        let receipt: ModuleStaticNativeIngressObservationReceipt = read(&self.receipt).await;
        assert_eq!(receipt.rollout_id, rollout);
        assert_eq!(
            serde_json::to_value(receipt.publication_key).unwrap(),
            ingress["publication_key"]
        );
        let serving_proof = fixture.target.join("serving-proof.json");
        let serving_config = fixture.admission_config(json!({
            "node_id": port, "receipt_file": self.receipt, "serving_file": serving_proof,
        }));
        let serving_signer = SigningKey::from_bytes(&[86; 32]);
        let now = Utc::now();
        let decision = fixture.sign_payload(
            operator,
            &serving_signer,
            "serving",
            json!({
                "receipt": receipt, "node_id": port, "issued_at": now,
                "authorized_until": now + chrono::Duration::seconds(if super::with_recovery_cli() { 90 } else { 30 }),
            }),
        );
        std::fs::write(&serving_proof, decision.to_string()).unwrap();
        let serving: ModuleStaticNativeServingHandoff = fixture
            .admission_cli(
                "update-serving",
                "SERVING",
                "SERVING",
                &serving_signer,
                serving_config,
            )
            .await;
        publish(&self.serving, &serving);

        let renewed = wait_generation(db, rollout, serving.lease_key, 2).await;
        assert_eq!(renewed.bridge.boot, boot);
        assert_eq!(renewed.bridge.ingress_port, self.port);
        fixture.activate(db, operator, &renewed).await;
        let after = wait_generation(db, rollout, serving.lease_key, renewed.generation + 1).await;
        assert_eq!(after.bridge.boot, boot);
        assert_eq!(after.bridge.ingress_port, self.port);
        assert!(after.expires_at > renewed.expires_at);
        assert_eq!(
            http.get(format!("{entry}/health"))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert_eq!(
            http.get(format!("{entry}/health/ready"))
                .send()
                .await
                .unwrap()
                .status(),
            200
        );
        assert_ne!(
            http.get(format!("{entry}/api/auth/me"))
                .send()
                .await
                .unwrap()
                .status(),
            503
        );
    }
}

fn at_microseconds(value: chrono::DateTime<Utc>) -> chrono::DateTime<Utc> {
    chrono::DateTime::from_timestamp_micros(value.timestamp_micros()).unwrap()
}

fn publish(path: &Path, body: &impl serde::Serialize) {
    let temp = path.with_extension("staging");
    std::fs::write(&temp, serde_json::to_vec(body).unwrap()).unwrap();
    std::fs::hard_link(&temp, path).unwrap();
    std::fs::remove_file(temp).unwrap();
}

async fn read<T: serde::de::DeserializeOwned>(path: &Path) -> T {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match std::fs::read(path) {
                Ok(bytes) => return serde_json::from_slice(&bytes).unwrap(),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    tokio::time::sleep(Duration::from_millis(30)).await
                }
                Err(e) => panic!("agent fixture record could not be read: {e}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("agent never published {}", path.display()))
}

async fn wait_generation(
    db: &DatabaseConnection,
    rollout: uuid::Uuid,
    key: uuid::Uuid,
    minimum: u64,
) -> ModuleStaticNativeServingLease {
    tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            let tx = db.begin().await.unwrap();
            let serving = load_serving_lease(&tx, rollout, key)
                .await
                .unwrap()
                .unwrap()
                .lease;
            tx.commit().await.unwrap();
            if serving.generation >= minimum {
                return serving;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await
    .expect("the agent must renew its own serving lease")
}

impl StockActivation {
    fn sign_payload(
        &self,
        operator: &ModuleCommandContext,
        signer: &SigningKey,
        action: &str,
        mut details: Value,
    ) -> Value {
        let plan = &self.launch["payload"];
        let common = json!({
            "contract": format!("rustok.core_update_{action}"),
            "actor_id": operator.actor_id, "placement": plan["placement"], "target": plan["target"],
            "operations_release_id": plan["operations_release_id"],
            "signer_key_digest": digest(signer.verifying_key().as_bytes()),
        });
        details
            .as_object_mut()
            .unwrap()
            .extend(common.as_object().unwrap().clone());
        signed(details, signer)
    }

    fn admission_config(&self, mut details: Value) -> Value {
        let plan = &self.launch["payload"];
        let common = json!({
            "controller_endpoint": self.controller_endpoint,
            "placement": plan["placement"], "target": plan["target"], "tools": self.tools,
        });
        details
            .as_object_mut()
            .unwrap()
            .extend(common.as_object().unwrap().clone());
        details
    }

    async fn admission_cli<T: serde::de::DeserializeOwned>(
        &self,
        action: &str,
        config_name: &str,
        signer_name: &str,
        signer: &SigningKey,
        config: Value,
    ) -> T {
        let path = self.target.join(format!("{action}.json"));
        std::fs::write(&path, config.to_string()).unwrap();
        let mut cmd = self.cli_command(action);
        cmd.env(format!("RUSTOK_INSTALL_UPDATE_{config_name}_CONFIG"), path)
            .env(
                format!("RUSTOK_INSTALL_{signer_name}_SUPERVISOR_PUBLIC_KEY"),
                public_key(signer),
            );
        let output = tokio::time::timeout(Duration::from_secs(9), cmd.output())
            .await
            .unwrap_or_else(|_| panic!("{action} did not finish before the deadline"))
            .unwrap();
        assert!(
            output.status.success(),
            "{action}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        cli_json(output)
    }
}
