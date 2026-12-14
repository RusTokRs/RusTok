use std::{
    io::{BufReader, Read},
    net::TcpListener,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::Utc;
use ed25519_dalek::{Signer, SigningKey};
use rustok_artifact_node_transport::GrpcInstallerController;
use rustok_modules::{
    CURRENT_OPERATIONS_TOOL_PROTOCOL, OPERATIONS_TOOL_RELEASE_CONTRACT, OperationsToolRelease,
    OperationsToolReleasePayload,
};
use rustok_worker_transport::MutualTlsClientConfig;
use sha2::{Digest, Sha256};
use tokio::{
    process::Command,
    time::{sleep, timeout},
};
use uuid::Uuid;

const CONTROLLER: &str = env!("CARGO_BIN_EXE_rustok-artifact-node-controller");

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn controller_digest() -> String {
    let mut file = BufReader::new(std::fs::File::open(CONTROLLER).unwrap());
    let mut hasher = Sha256::new();
    let mut buf = [0; 64 * 1024];
    loop {
        let count = file.read(&mut buf).unwrap();
        if count == 0 {
            break;
        }
        hasher.update(&buf[..count]);
    }
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn sign(payload: OperationsToolReleasePayload, key: &SigningKey) -> OperationsToolRelease {
    let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
    OperationsToolRelease {
        payload,
        signature: STANDARD.encode(key.sign(&bytes).to_bytes()),
    }
}

fn command(
    dir: &Path,
    address: &str,
    release: &OperationsToolRelease,
    key: &SigningKey,
) -> Command {
    let allowed = std::fs::read_to_string(dir.join("allowed.sha256")).unwrap();
    let identity = serde_json::json!({
        "release": release,
        "trusted_signer_public_key": STANDARD.encode(key.verifying_key().to_bytes()),
        "allowed_certificate_fingerprints": [allowed.trim()],
    });
    let mut command = Command::new(CONTROLLER);
    command
        .env(
            "RUSTOK_ARTIFACT_NODE_CONTROLLER_DATABASE_URL",
            "invalid-ambient-dsn",
        )
        .env_remove("RUSTOK_ARTIFACT_NODE_CONTROLLER_AGENT_IDENTITIES_JSON")
        .env_remove("RUSTOK_ARTIFACT_NODE_CONTROLLER_NATIVE_AGENT_IDENTITIES_JSON")
        .env(
            "RUSTOK_ARTIFACT_NODE_CONTROLLER_INSTALLER_IDENTITY_JSON",
            identity.to_string(),
        )
        .env("RUSTOK_ARTIFACT_NODE_CONTROLLER_LISTEN_ADDR", address)
        .env(
            "RUSTOK_ARTIFACT_NODE_CONTROLLER_SERVER_CERT_PEM",
            dir.join("server.crt"),
        )
        .env(
            "RUSTOK_ARTIFACT_NODE_CONTROLLER_SERVER_KEY_PEM",
            dir.join("server.key"),
        )
        .env(
            "RUSTOK_ARTIFACT_NODE_CONTROLLER_CLIENT_CA_PEM",
            dir.join("ca.crt"),
        )
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

fn client(dir: &Path, name: &str, address: &str) -> GrpcInstallerController {
    let read = |file: &str| std::fs::read(dir.join(file)).unwrap();
    let tls = MutualTlsClientConfig::new(
        read(&format!("{name}.crt")),
        read(&format!("{name}.key")),
        read("ca.crt"),
        "localhost",
    )
    .unwrap();
    GrpcInstallerController::new(format!("https://{address}"), &tls).unwrap()
}

#[tokio::test]
#[ignore = "requires disposable TLS fixture files documented in the controller README"]
async fn controller_binary_proves_identity_over_mtls_without_contacting_database() {
    let dir = PathBuf::from(std::env::var_os("RUSTOK_INSTALLER_CONTROLLER_TEST_TLS_DIR").unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    drop(listener);
    let key = SigningKey::from_bytes(&[47; 32]);
    let now = Utc::now();
    let payload = OperationsToolReleasePayload {
        contract: OPERATIONS_TOOL_RELEASE_CONTRACT.into(),
        release_id: Uuid::new_v4(),
        version: "controller-test-fixture".into(),
        protocol_revision: CURRENT_OPERATIONS_TOOL_PROTOCOL,
        package_digest: digest(b"identity test, not an install package"),
        controller_digest: controller_digest(),
        reconciler_digest: digest(b"identity test, no reconciler"),
        agent_digest: digest(b"identity test, no agent"),
        signer_key_digest: digest(&key.verifying_key().to_bytes()),
        issued_at: now - chrono::Duration::minutes(1),
        expires_at: now + chrono::Duration::hours(1),
    };
    let release = sign(payload.clone(), &key);

    let mut wrong_image = payload.clone();
    wrong_image.controller_digest = digest(b"different executable");
    let refused = timeout(
        Duration::from_secs(10),
        command(&dir, &address, &sign(wrong_image, &key), &key).output(),
    )
    .await
    .expect("wrong image must be rejected at startup")
    .unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("running installer controller image does not match")
    );

    let installer_fingerprint = std::fs::read_to_string(dir.join("allowed.sha256")).unwrap();
    let overlap = serde_json::json!([{
        "certificate_fingerprint": installer_fingerprint.trim(),
        "node_id": Uuid::new_v4(),
        "agent_id": "fixture-agent",
    }]);
    let refused = timeout(
        Duration::from_secs(10),
        command(&dir, &address, &release, &key)
            .env(
                "RUSTOK_ARTIFACT_NODE_CONTROLLER_AGENT_IDENTITIES_JSON",
                overlap.to_string(),
            )
            .output(),
    )
    .await
    .expect("overlapping certificate scopes must be rejected at startup")
    .unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr)
            .contains("also authorized as an artifact node agent")
    );

    let mut child = command(&dir, &address, &release, &key).spawn().unwrap();
    let authorized = client(&dir, "allowed", &address);
    timeout(Duration::from_secs(20), async {
        loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "controller exited before the probe"
            );
            if authorized.verify_identity(&payload).await.is_ok() {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("authorized challenge must bind the running controller");

    let unlisted = client(&dir, "unlisted", &address);
    let denied = unlisted
        .verify_identity(&payload)
        .await
        .expect_err("unlisted installer");
    assert!(
        denied.to_ascii_lowercase().contains("permission"),
        "{denied}"
    );

    let mut different = payload;
    different.release_id = Uuid::new_v4();
    let denied = authorized
        .verify_identity(&different)
        .await
        .expect_err("wrong expected release");
    assert!(denied.contains("differs from the verified operations release"));

    child.kill().await.expect("stop only the test controller");
}
