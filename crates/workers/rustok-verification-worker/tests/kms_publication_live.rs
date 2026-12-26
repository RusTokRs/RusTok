//! Independent verifier of the production publisher's Transit KMS result.
use std::{fs, path::PathBuf, time::Duration};

use rustok_modules::{
    ModuleArtifactDescriptor, OciArtifactReference, TrustVerificationRequest, TrustVerifier,
};
use rustok_verification_worker::{
    CosignExecutionEnvironment, CosignTrustVerifier, VerificationPolicy, VerificationTrustRoot,
    VerificationWorker,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Published {
    reference: OciArtifactReference,
    descriptor: ModuleArtifactDescriptor,
}

#[derive(Deserialize)]
struct Fixture {
    cosign: PathBuf,
    cosign_digest: String,
}

#[tokio::test]
#[ignore = "requires real KMS-signed publication fixture"]
async fn independent_verifier_accepts_kms_publication_only_on_private_policy() {
    let root = PathBuf::from(std::env::var_os("RUSTOK_KMS_PUBLICATION_FIXTURE").unwrap());
    let fixture: Fixture =
        serde_json::from_slice(&fs::read(root.join("publication.json")).unwrap()).unwrap();
    let published: Published =
        serde_json::from_slice(&fs::read(root.join("published.json")).unwrap()).unwrap();
    let policy: VerificationPolicy =
        serde_json::from_slice(&fs::read(root.join("policy.json")).unwrap()).unwrap();
    let request = TrustVerificationRequest {
        reference: published.reference,
        descriptor: published.descriptor,
        trust_policy_revision: policy.trust_policy_revision,
        capability_policy_revision: policy.capability_policy_revision,
        expected_alloy_workspace_provenance: None,
    };
    let build = |policy: VerificationPolicy| {
        let verifier = CosignTrustVerifier::new(
            policy.clone(),
            fixture.cosign.clone(),
            fixture.cosign_digest.clone(),
            Duration::from_secs(90),
            CosignExecutionEnvironment::from_deployment().unwrap(),
        )
        .unwrap();
        VerificationWorker::new(verifier, policy).unwrap()
    };
    let private = build(policy.clone());
    let decision = private.verify(request.clone()).await.unwrap();
    assert!(decision.admitted_for(&request));
    assert_eq!(decision.signer_identity, "fixture-transit");
    // A separately deployed ordinary KMS verifier cannot treat key-only
    // evidence as transparent, even when its public key is identical.
    let mut transparent = policy;
    transparent.trust_root.active = VerificationTrustRoot::KmsKey {
        key_reference: root.join("transit.pub").to_string_lossy().into_owned(),
        signer_identity: "fixture-transit".into(),
        require_transparency_bundle: true,
    };
    assert!(build(transparent).verify(request).await.is_err());
}
