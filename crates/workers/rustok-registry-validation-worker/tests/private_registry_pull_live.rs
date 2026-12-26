//! Opt-in mounted proof. The support script creates a disposable real
//! Distribution registry, TLS identities and pinned broker executables.
use std::{path::Path, time::Duration};

use rustok_modules::{
    ArtifactAdmissionLimits, ArtifactPayloadSource, ArtifactRegistry, OciArtifactReference,
};
use rustok_verification_transport::GrpcArtifactRegistry;
use rustok_worker_transport::MutualTlsClientConfig;
use sha2::{Digest, Sha256};
use tokio::process::{Child, Command};
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint};

fn file(root: &Path, name: &str) -> Vec<u8> {
    std::fs::read(root.join(name)).unwrap()
}

fn tls(root: &Path, client: &str) -> ClientTlsConfig {
    MutualTlsClientConfig::new(
        file(root, &format!("{client}.pem")),
        file(root, &format!("{client}.key")),
        file(root, "ca.pem"),
        "localhost",
    )
    .unwrap()
    .tls_config()
}

async fn mount_worker(
    root: &Path,
    broker: &str,
    reference: &OciArtifactReference,
) -> (Child, Endpoint, GrpcArtifactRegistry) {
    let bound = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = bound.local_addr().unwrap();
    drop(bound);
    let policy = serde_json::json!([{
        "peer_fingerprint": String::from_utf8(file(root, "allowed.fingerprint")).unwrap().trim(),
        "repositories": [{"registry": reference.registry, "repository": reference.repository}]
    }]);
    let broker_digest = format!("sha256:{}", hex::encode(Sha256::digest(file(root, broker))));
    let mut child = Command::new(env!("CARGO_BIN_EXE_rustok-registry-pull-worker"))
        .kill_on_drop(true)
        .env_clear()
        .env("RUSTOK_INSTANCE_ROOT", root)
        .env("RUSTOK_REGISTRY_PULL_LISTEN_ADDR", address.to_string())
        .env(
            "RUSTOK_REGISTRY_PULL_SERVER_CERT_PEM",
            root.join("worker.pem"),
        )
        .env(
            "RUSTOK_REGISTRY_PULL_SERVER_KEY_PEM",
            root.join("worker.key"),
        )
        .env("RUSTOK_REGISTRY_PULL_CLIENT_CA_PEM", root.join("ca.pem"))
        .env("RUSTOK_REGISTRY_PULL_REQUEST_TIMEOUT_MS", "360000")
        .env("RUSTOK_REGISTRY_PULL_CONCURRENCY_LIMIT", "2")
        .env("RUSTOK_REGISTRY_PULL_MAX_MESSAGE_SIZE", "524288")
        .env("RUSTOK_REGISTRY_PULL_PEER_POLICY_JSON", policy.to_string())
        .env("RUSTOK_REGISTRY_PULL_CREDENTIAL_BROKER", broker)
        .env(
            "RUSTOK_REGISTRY_PULL_CREDENTIAL_BROKER_DIGEST",
            broker_digest,
        )
        // Verified native TLS trust, never disabled certificate checks.
        .env("SSL_CERT_FILE", root.join("ca.pem"))
        .env("TMPDIR", root.join("stage"))
        .spawn()
        .unwrap();
    let endpoint = Endpoint::from_shared(format!("https://{address}")).unwrap();
    let registry = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "pull worker exited before listening"
            );
            if let Ok(registry) =
                GrpcArtifactRegistry::connect_with_tls(endpoint.clone(), tls(root, "allowed")).await
            {
                break registry;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("private registry worker startup deadline");
    (child, endpoint, registry)
}

fn broker_calls(root: &Path) -> usize {
    match std::fs::read_to_string(root.join("valid.calls")) {
        Ok(calls) => calls.lines().count(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => panic!("could not read disposable broker call count: {error}"),
    }
}

#[tokio::test]
#[ignore = "requires a disposable HTTPS OCI Distribution registry; run tests/support/run_private_registry_pull_fixture.py"]
async fn private_registry_pull_through_mounted_worker() {
    let root = std::path::PathBuf::from(
        std::env::var_os("RUSTOK_TEST_PRIVATE_REGISTRY_FIXTURE").expect("fixture root"),
    );
    let reference: OciArtifactReference =
        serde_json::from_slice(&file(&root, "reference.json")).unwrap();
    let expected = file(&root, "payload.bin");
    assert!(
        expected.len() > 2 * 64 * 1024,
        "fixture must exercise multi-frame streaming"
    );
    let limits = ArtifactAdmissionLimits::default();
    let (mut worker, endpoint, registry) = mount_worker(&root, "valid-broker", &reference).await;
    let before = broker_calls(&root);
    let mut wrong = reference.clone();
    wrong.repository.push_str("/other");
    assert!(registry.fetch(&wrong, limits).await.is_err());

    let denied = GrpcArtifactRegistry::connect_with_tls(endpoint.clone(), tls(&root, "denied"))
        .await
        .unwrap();
    assert!(denied.fetch(&reference, limits).await.is_err());
    let no_client_cert = ClientTlsConfig::new()
        .ca_certificate(Certificate::from_pem(file(&root, "ca.pem")))
        .domain_name("localhost");
    if let Ok(anonymous) = GrpcArtifactRegistry::connect_with_tls(endpoint, no_client_cert).await {
        assert!(anonymous.fetch(&reference, limits).await.is_err());
    }
    assert_eq!(
        broker_calls(&root),
        before,
        "denied peers and destinations must not invoke the credential broker"
    );

    let package = registry.fetch(&reference, limits).await.unwrap();
    assert_eq!(package.reference, reference);
    package.verify(limits).await.unwrap();
    let ArtifactPayloadSource::TemporaryFile(path) = package.payload else {
        panic!("expected locally streamed staging")
    };
    assert_eq!(tokio::fs::read(&path).await.unwrap(), expected);
    tokio::fs::remove_file(path).await.unwrap();
    assert_eq!(broker_calls(&root), before + 1);

    let smaller = ArtifactAdmissionLimits::new(limits.max_descriptor_bytes, 1).unwrap();
    assert!(registry.fetch(&reference, smaller).await.is_err());
    let mut missing = reference.clone();
    missing.digest = format!("sha256:{}", "0".repeat(64));
    assert!(registry.fetch(&missing, limits).await.is_err());
    worker.kill().await.unwrap();
    assert!(
        registry.fetch(&reference, limits).await.is_err(),
        "no anonymous fallback on worker loss"
    );

    for broker in [
        "expired-broker",
        "wrong-scope-broker",
        "publication-broker",
        "bad-auth-broker",
    ] {
        let (mut worker, _, registry) = mount_worker(&root, broker, &reference).await;
        assert!(
            registry.fetch(&reference, limits).await.is_err(),
            "invalid fixture broker must fail closed"
        );
        worker.kill().await.unwrap();
    }
    assert_eq!(
        std::fs::read_dir(root.join("stage")).unwrap().count(),
        0,
        "worker staging must be cleaned"
    );
}
