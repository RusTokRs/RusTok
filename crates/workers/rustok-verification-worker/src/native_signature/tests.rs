//! Explicit integration with the actual digest-pinned Cosign executable.
//! The only private keys are disposable local fixtures, never deployment KMS.
use super::*;
use rustok_modules::{
    NATIVE_SERVER_SIGNATURE_MEDIA_TYPE, NativeCandidateLeaseRequest,
    NativeServerSignatureDescriptor, OciArtifactReference, native_server_signature_descriptor,
};
use serde_json::json;
use uuid::Uuid;

#[derive(Clone)]
struct FixtureRegistry {
    artifact: OciArtifactReference,
    artifact_manifest: Vec<u8>,
    signature_manifest: Vec<u8>,
    bundle: Vec<u8>,
}

impl FixtureRegistry {
    fn signature_reference(&self) -> OciArtifactReference {
        OciArtifactReference {
            digest: sha256(&self.signature_manifest),
            ..self.artifact.clone()
        }
    }

    fn descriptor(
        &self,
        artifact: &OciArtifactReference,
        signature: &OciArtifactReference,
    ) -> Result<NativeServerSignatureDescriptor, NativeServerPublicationError> {
        native_server_signature_descriptor(
            artifact,
            signature,
            &self.artifact_manifest,
            &self.signature_manifest,
        )
    }
}

#[async_trait]
impl NativeServerSignatureBundleReader for FixtureRegistry {
    async fn read_bundle(
        &self,
        artifact: &OciArtifactReference,
        signature: &OciArtifactReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        self.descriptor(artifact, signature)?
            .verify_bundle(artifact, &self.bundle)?;
        Ok(self.bundle.clone())
    }
}

fn registry(bundle: Vec<u8>, artifact_manifest: Vec<u8>) -> FixtureRegistry {
    let artifact = OciArtifactReference {
        registry: "registry.fixture.invalid".into(),
        repository: "scaffold/native".into(),
        digest: sha256(&artifact_manifest),
    };
    let descriptor = |media: &str, digest: &str, size: usize| json!({"mediaType":media,"digest":digest,"size":size});
    let signature_manifest=serde_json::to_vec(&json!({
        "schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json",
        "artifactType":NATIVE_SERVER_SIGNATURE_MEDIA_TYPE,
        "config":descriptor("application/vnd.oci.empty.v1+json",&sha256(b"{}"),2),
        "layers":[descriptor(NATIVE_SERVER_SIGNATURE_MEDIA_TYPE,&sha256(&bundle),bundle.len())],
        "subject":descriptor("application/vnd.oci.image.manifest.v1+json",&artifact.digest,artifact_manifest.len()),
    })).unwrap();
    FixtureRegistry {
        artifact,
        artifact_manifest,
        signature_manifest,
        bundle,
    }
}

fn run(program: &Path, dir: &Path, args: &[&str]) {
    let output = std::process::Command::new(program)
        .args(args)
        .env_clear()
        .env("HOME", dir)
        .env("COSIGN_PASSWORD", "")
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "fixture Cosign failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn signed_fixture(
    program: &Path,
    dir: &Path,
    artifact_manifest: Vec<u8>,
    key_prefix: &str,
) -> FixtureRegistry {
    let initial = registry(Vec::new(), artifact_manifest.clone());
    std::fs::write(
        dir.join("subject"),
        native_server_signature_payload(&initial.artifact).unwrap(),
    )
    .unwrap();
    let bundle = format!("{key_prefix}.bundle.json");
    let key = format!("{key_prefix}.key");
    run(
        program,
        dir,
        &[
            "sign-blob",
            "--yes",
            "--key",
            &key,
            "--signing-config",
            "signing.json",
            "--trusted-root",
            "trust.json",
            "--bundle",
            &bundle,
            "subject",
        ],
    );
    registry(std::fs::read(dir.join(bundle)).unwrap(), artifact_manifest)
}

fn command(reader: &FixtureRegistry) -> NativeServerPublicationCommand {
    NativeServerPublicationCommand {
        attempt_id: uuid::Uuid::new_v4(),
        publication_id: Uuid::new_v4(),
        lease_request: NativeCandidateLeaseRequest {
            build_id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
        },
        lease_id: Uuid::new_v4(),
        artifact: reader.artifact.clone(),
        signature: reader.signature_reference(),
        policy_revision: "fixture-policy".into(),
    }
}

fn authority(command: &NativeServerPublicationCommand) -> NativeServerPublicationAuthority {
    NativeServerPublicationAuthority {
        worker_id: Uuid::new_v4(),
        policy_revision: command.policy_revision.clone(),
        target: "x86_64-unknown-linux-gnu".into(),
        source_lock_digest: sha256(b"lock"),
        toolchain_digest: sha256(b"toolchain"),
        publisher_config_digest: sha256(b"publisher"),
        registry: command.artifact.registry.clone(),
        repository: command.artifact.repository.clone(),
        signer_identity: "fixture-kms-public-key".into(),
        include_iggy: false,
    }
}

#[tokio::test]
#[ignore = "requires explicitly supplied real Cosign executable and its SHA256; disposable local test keys only"]
async fn native_server_signature_actual_cosign_bundle() {
    let program = PathBuf::from(
        std::env::var_os("RUSTOK_NATIVE_COSIGN_TEST_BIN").expect("explicit Cosign path"),
    );
    let program_digest =
        std::env::var("RUSTOK_NATIVE_COSIGN_TEST_SHA256").expect("explicit Cosign binary digest");
    validate_program(&program, &program_digest).unwrap();
    let home = new_trust_home().unwrap();
    let dir = home.path();
    run(
        &program,
        dir,
        &["signing-config", "create", "--out", "signing.json"],
    );
    run(
        &program,
        dir,
        &["trusted-root", "create", "--out", "trust.json"],
    );
    run(
        &program,
        dir,
        &["generate-key-pair", "--output-key-prefix", "correct"],
    );
    run(
        &program,
        dir,
        &["generate-key-pair", "--output-key-prefix", "wrong"],
    );
    // The manifest is a real local OCI descriptor, but not a production Core.
    let artifact_manifest=serde_json::to_vec(&json!({
        "schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json",
        "config":{"mediaType":"application/vnd.rustok.native-server.config+json","digest":sha256(b"fixture config"),"size":14},
        "layers":[{"mediaType":"application/vnd.rustok.native-server.executable","digest":sha256(b"fixture executable"),"size":18}],
    })).unwrap();
    let good = signed_fixture(&program, dir, artifact_manifest.clone(), "correct").await;
    let bad_key = signed_fixture(&program, dir, artifact_manifest.clone(), "wrong").await;
    let mut bad_signature_json: serde_json::Value = serde_json::from_slice(&good.bundle).unwrap();
    bad_signature_json["messageSignature"]["signature"] = json!("AAAA");
    let forged = registry(
        serde_json::to_vec(&bad_signature_json).unwrap(),
        artifact_manifest.clone(),
    );
    let cmd = command(&good);
    let auth = authority(&cmd);
    let key_path = dir.join("correct.pub");
    let trusted_root_path = dir.join("trust.json");
    let policy = NativeServerSignaturePolicy {
        policy_revision: auth.policy_revision.clone(),
        registry: auth.registry.clone(),
        repository: auth.repository.clone(),
        signer_identity: auth.signer_identity.clone(),
        public_key_digest: sha256(&std::fs::read(&key_path).unwrap()),
        public_key_path: key_path.clone(),
        trusted_root_digest: sha256(&std::fs::read(&trusted_root_path).unwrap()),
        trusted_root_path,
        require_transparency_log: false,
        require_signed_timestamp: false, // explicit local key-only fixture
    };
    let make = |reader| {
        CosignNativeServerSignatureVerifier::new(
            policy.clone(),
            reader,
            program.clone(),
            program_digest.clone(),
            Duration::from_secs(20),
            CosignExecutionEnvironment::default(),
        )
        .unwrap()
    };
    let verifier = make(good.clone());
    let decision = verifier.verify_signature(&cmd, &auth).await.unwrap();
    assert!(decision.verified);
    assert_eq!(decision.signature, cmd.signature);
    assert!(
        verifier
            .verify_signature(&cmd, &auth)
            .await
            .unwrap()
            .verified
    );
    // Build evidence uses the very same current exact-reference signature
    // protocol but over a distinct OCI referrer whose subject is the server.
    // A server signature copied onto that evidence must fail even if the
    // referrer's metadata points at the correct evidence digest.
    let evidence_payload = br#"{"contract":"rustok.native-server.build-evidence","fixture":true}"#;
    let evidence_manifest = serde_json::to_vec(&json!({
        "schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": rustok_modules::NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE,
        "config": {"mediaType": "application/vnd.oci.empty.v1+json", "digest": sha256(b"{}"), "size": 2},
        "layers": [{"mediaType": rustok_modules::NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE,
            "digest": sha256(evidence_payload), "size": evidence_payload.len()}],
        "subject": {"mediaType": "application/vnd.oci.image.manifest.v1+json",
            "digest": good.artifact.digest, "size": artifact_manifest.len()},
    })).unwrap();
    let evidence_ref = OciArtifactReference {
        digest: sha256(&evidence_manifest),
        ..good.artifact.clone()
    };
    let descriptor = rustok_modules::native_server_build_evidence_descriptor(
        &good.artifact,
        &evidence_ref,
        &artifact_manifest,
        &evidence_manifest,
    )
    .unwrap();
    assert_eq!(descriptor.digest, sha256(evidence_payload));
    std::fs::remove_file(dir.join("correct.bundle.json")).unwrap();
    let evidence = signed_fixture(&program, dir, evidence_manifest.clone(), "correct").await;
    let mut evidence_cmd = cmd.clone();
    evidence_cmd.artifact = evidence.artifact.clone();
    evidence_cmd.signature = evidence.signature_reference();
    let refs = rustok_modules::NativeServerBuildEvidenceReference {
        artifact: evidence_cmd.artifact.clone(),
        signature: evidence_cmd.signature.clone(),
    };
    refs.validate_for(&cmd.artifact, &cmd.signature).unwrap();
    assert!(
        make(evidence.clone())
            .verify_signature(&evidence_cmd, &auth)
            .await
            .unwrap()
            .verified
    );
    let swapped = registry(good.bundle.clone(), evidence_manifest);
    evidence_cmd.signature = swapped.signature_reference();
    assert!(
        make(swapped)
            .verify_signature(&evidence_cmd, &auth)
            .await
            .is_err()
    );
    println!(
        "NATIVE_BUILD_EVIDENCE_SIGNATURE artifact={} signature={} bundle={} server_signature_substitution_rejected=true",
        evidence.artifact.digest,
        evidence.signature_reference().digest,
        sha256(&evidence.bundle)
    );

    // Wrong key signed the SAME canonical payload, so metadata alone passes.
    assert!(
        make(bad_key.clone())
            .verify_signature(&command(&bad_key), &auth)
            .await
            .is_err()
    );
    assert!(
        make(forged.clone())
            .verify_signature(&command(&forged), &auth)
            .await
            .is_err()
    );
    let mut altered = good.clone();
    altered.signature_manifest.push(b' ');
    assert!(make(altered).verify_signature(&cmd, &auth).await.is_err());
    let mut stale = cmd.clone();
    stale.signature.digest = sha256(b"mutable tag substitute");
    assert!(verifier.verify_signature(&stale, &auth).await.is_err());
    let mut wrong_repo = cmd.clone();
    wrong_repo.artifact.repository = "scaffold/other".into();
    assert!(verifier.verify_signature(&wrong_repo, &auth).await.is_err());
    let mut wrong_authority = auth.clone();
    wrong_authority.policy_revision = "other-policy".into();
    assert!(
        verifier
            .verify_signature(&cmd, &wrong_authority)
            .await
            .is_err()
    );
    // Same signed digest cannot satisfy an explicitly stricter logging policy.
    let mut strict = policy.clone();
    strict.require_transparency_log = true;
    let strict_verifier = CosignNativeServerSignatureVerifier::new(
        strict,
        good.clone(),
        program.clone(),
        program_digest.clone(),
        Duration::from_secs(20),
        CosignExecutionEnvironment::default(),
    )
    .unwrap();
    assert!(strict_verifier.verify_signature(&cmd, &auth).await.is_err());
    std::fs::write(&key_path, std::fs::read(dir.join("wrong.pub")).unwrap()).unwrap();
    assert!(verifier.verify_signature(&cmd, &auth).await.is_err());
    println!(
        "NATIVE_SIGNATURE_EVIDENCE artifact={} bundle_manifest={} bundle_hash={} cosign={} reverified=true wrong_key_rejected=true wrong_signature_rejected=true",
        cmd.artifact.digest,
        cmd.signature.digest,
        sha256(&good.bundle),
        program_digest
    );
}
