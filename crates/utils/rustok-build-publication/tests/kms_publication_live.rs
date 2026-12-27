//! Opt-in test of the real credential broker, strict OCI publisher and Cosign
//! KMS signature+attestation path on disposable loopback infrastructure.
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use rustok_build_publication::{
    CommandRegistryCredentialBroker, CosignArtifactSigner, CosignSigningEnvironment,
    CosignSigningMode, SignedOciArtifactPublicationError, publish_signed_oci_artifact,
};
use rustok_modules::{
    ArtifactAdmissionLimits, OciArtifactEvidence, OciArtifactPublicationBundle,
    OciArtifactPublicationTarget,
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
struct Fixture {
    target: OciArtifactPublicationTarget,
    cosign: PathBuf,
    cosign_digest: String,
    broker: PathBuf,
    broker_digest: String,
    key_reference: String,
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn evidence(document: serde_json::Value) -> OciArtifactEvidence {
    let bytes = serde_json::to_vec(&document).unwrap();
    OciArtifactEvidence {
        digest: digest(&bytes),
        bytes,
    }
}

fn bundle(version: &str) -> OciArtifactPublicationBundle {
    let payload = b"\x00asm\x0d\x00\x01\x00".to_vec();
    let payload_digest = digest(&payload);
    let descriptor = serde_json::from_value(json!({
        "schema_version": 4, "slug": "kms_fixture_module", "version": version,
        "payload_kind": "wasm_component", "module_kind": "optional",
        "runtime_abi": "rustok:module/runtime@1", "platform_compatibility": "*",
        "entrypoint": "module.wasm", "artifact_digest": payload_digest,
    }))
    .unwrap();
    let sbom = evidence(json!({
        "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": {"component": {"type": "application", "name": "kms_fixture_module",
            "licenses": [{"license": {"id": "MIT"}}]}}, "components": []
    }));
    let provenance = evidence(json!({
        "_type": "https://in-toto.io/Statement/v1", "predicateType": "https://slsa.dev/provenance/v1",
        "subject": [{"name": "module.wasm", "digest": {"sha256": payload_digest.strip_prefix("sha256:").unwrap()}}],
        "predicate": {"buildDefinition": {"buildType": "https://rustok.dev/build/wasm/v1", "externalParameters": {
            "source": {"uri": "https://fixture.rustok.invalid/source", "ref": "refs/heads/main"}}},
            "runDetails": {"builder": {"id": "https://fixture.rustok.invalid/builder"}}}
    }));
    OciArtifactPublicationBundle {
        descriptor,
        payload_media_type: "application/vnd.rustok.wasm.component.v1+wasm".into(),
        payload,
        sbom,
        provenance,
    }
}

fn make_signer(fixture: &Fixture, mount: &Path) -> CosignArtifactSigner {
    CosignArtifactSigner::new(
        fixture.cosign.clone(),
        fixture.cosign_digest.clone(),
        fixture.key_reference.clone(),
        fixture.target.clone(),
        CosignSigningMode::PrivateKeyOnly,
        CosignSigningEnvironment::from_mount(Some(mount)).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
#[ignore = "requires isolated TLS Vault Transit and OCI registry fixture"]
async fn kms_publication_signs_exact_digest_and_rejects_wrong_scope_before_broker() {
    let root = PathBuf::from(std::env::var_os("RUSTOK_KMS_PUBLICATION_FIXTURE").unwrap());
    let fixture: Fixture =
        serde_json::from_slice(&fs::read(root.join("publication.json")).unwrap()).unwrap();
    let broker =
        CommandRegistryCredentialBroker::new(fixture.broker.clone(), fixture.broker_digest.clone())
            .unwrap();
    let signer = make_signer(&fixture, &root.join("signer-env.json"));
    let mut foreign = fixture.target.clone();
    foreign.repository = "rustok/not-authorized".into();
    let limits = ArtifactAdmissionLimits::default();
    let timeout = Duration::from_secs(90);
    let margin = Duration::from_secs(10);
    assert!(matches!(
        publish_signed_oci_artifact(
            &broker,
            &signer,
            &foreign,
            bundle("1.0.0"),
            limits,
            timeout,
            margin
        )
        .await,
        Err(SignedOciArtifactPublicationError::Rejected)
    ));
    assert!(!root.join("broker.calls").exists());
    let good = bundle("1.0.0");
    let descriptor = good.descriptor.clone();
    let receipt = publish_signed_oci_artifact(
        &broker,
        &signer,
        &fixture.target,
        good,
        limits,
        timeout,
        margin,
    )
    .await
    .unwrap();
    assert_eq!(receipt.artifact.registry, fixture.target.registry);
    assert_eq!(receipt.artifact.repository, fixture.target.repository);
    assert_ne!(receipt.artifact.digest, receipt.signature_manifest.digest);
    assert_eq!(
        receipt.signature_manifest.repository,
        fixture.target.repository
    );
    fs::write(root.join("published.json"), serde_json::to_vec(&json!({"reference": receipt.artifact, "signature_manifest": receipt.signature_manifest, "descriptor": descriptor})).unwrap()).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("broker.calls")).unwrap(),
        "publish\n"
    );
    let denied = make_signer(&fixture, &root.join("denied-env.json"));
    assert!(matches!(
        publish_signed_oci_artifact(
            &broker,
            &denied,
            &fixture.target,
            bundle("1.0.1"),
            limits,
            timeout,
            margin
        )
        .await,
        Err(SignedOciArtifactPublicationError::Rejected)
    ));
    assert_eq!(
        fs::read_to_string(root.join("broker.calls")).unwrap(),
        "publish\npublish\n"
    );
}
