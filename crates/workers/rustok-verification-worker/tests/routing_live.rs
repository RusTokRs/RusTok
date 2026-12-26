//! Opt-in independent mTLS/OCI verification using the shared disposable
//! signed-admission fixture. No production registry or credentials are used.
use std::{path::PathBuf, time::Duration};

use rustok_modules::{
    ModuleArtifactDescriptor, OciArtifactReference, TrustVerificationError,
    TrustVerificationRequest, TrustVerifier,
};
use rustok_verification_transport::GrpcTrustVerifier;
use rustok_worker_transport::MutualTlsClientConfig;
use serde::Deserialize;
use tonic::transport::Endpoint;

#[derive(Deserialize)]
struct Fixture {
    verification_endpoint: String,
    artifacts: Vec<Artifact>,
}

#[derive(Deserialize)]
struct Artifact {
    label: String,
    reference: OciArtifactReference,
    descriptor: ModuleArtifactDescriptor,
}

#[tokio::test]
#[ignore = "requires disposable signed OCI and mTLS verifier fixture"]
async fn routed_verification_isolates_live_oci_evidence() {
    let root = PathBuf::from(std::env::var_os("RUSTOK_SIGNED_ADMISSION_FIXTURE").unwrap());
    let fixture: Fixture =
        serde_json::from_slice(&std::fs::read(root.join("fixture.json")).unwrap()).unwrap();
    let tls = MutualTlsClientConfig::new(
        std::fs::read(root.join("verify-client.pem")).unwrap(),
        std::fs::read(root.join("verify-client.key")).unwrap(),
        std::fs::read(root.join("ca.pem")).unwrap(),
        "localhost",
    )
    .unwrap();
    let verifier = GrpcTrustVerifier::connect_with_tls(
        Endpoint::from_shared(fixture.verification_endpoint).unwrap(),
        tls.tls_config(),
    )
    .await
    .unwrap();
    verifier.check_readiness().await.unwrap();

    let request = |label: &str| {
        let artifact = fixture
            .artifacts
            .iter()
            .find(|case| case.label == label)
            .unwrap();
        TrustVerificationRequest {
            reference: artifact.reference.clone(),
            descriptor: artifact.descriptor.clone(),
            trust_policy_revision: 3,
            capability_policy_revision: 5,
            expected_alloy_workspace_provenance: None,
        }
    };
    let private = request("valid");
    let accepted = verifier.verify(private.clone()).await.unwrap();
    assert!(accepted.admitted_for(&private));
    assert_eq!(accepted.signer_identity, "fixture-first-party");

    let mut stale = request("valid");
    stale.trust_policy_revision += 1;
    assert!(matches!(
        verifier.verify(stale).await,
        Err(TrustVerificationError::InvalidRequest(_))
    ));
    assert!(matches!(
        verifier.verify(request("unapproved_repository")).await,
        Err(TrustVerificationError::InvalidRequest(_))
    ));

    // The artifact has the known local key but no transparency evidence.
    // Its repository selects the ordinary KMS policy, never the admitted
    // private policy, even though the signer could verify with that key.
    assert!(
        verifier
            .verify(request("transparent_without_log"))
            .await
            .is_err()
    );
    for case in ["unsigned", "wrong_key", "bad_provenance", "bad_sbom"] {
        assert!(verifier.verify(request(case)).await.is_err(), "{case}");
    }
    // A failed transparency route must neither disable nor weaken the
    // private route. Use a second immutable artifact after all denials.
    let fresh = request("fresh_after_loss");
    assert!(
        verifier
            .verify(fresh.clone())
            .await
            .unwrap()
            .admitted_for(&fresh)
    );

    std::fs::write(root.join("stop-workers"), b"stop").unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while !root.join("workers-stopped").exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("fixture must settle both workers");
    assert!(verifier.verify(private).await.is_err());
}
