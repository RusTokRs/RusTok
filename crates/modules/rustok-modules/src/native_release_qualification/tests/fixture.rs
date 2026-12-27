use super::*;
use crate::{
    NativeBuildInputPolicyEntry, NativeServerPublicationAuthorizer,
    NativeServerPublicationVerification, NativeServerPublicationVerifier, OciArtifactReference,
};
use ed25519_dalek::{Signature, VerifyingKey};

pub(super) fn reference(data: &[u8]) -> OciArtifactReference {
    OciArtifactReference {
        registry: "registry.fixture.invalid".into(),
        repository: "native/qualification".into(),
        digest: sha256_digest(data),
    }
}

#[derive(Clone)]
pub(super) struct PublicationAuthority(pub(super) NativeServerPublicationAuthority);
#[async_trait]
impl NativeServerPublicationAuthorizer for PublicationAuthority {
    async fn authorize_publication_intent(
        &self,
        _: &DatabaseTransaction,
        _: &crate::NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError> {
        Ok(self.0.clone())
    }
    async fn authorize_publication(
        &self,
        _: &DatabaseTransaction,
        _: &NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationAuthority, NativeServerPublicationError> {
        Ok(self.0.clone())
    }
}

pub(super) struct FixturePublicationVerifier {
    pub(super) key: VerifyingKey,
    pub(super) manifest: Vec<u8>,
    pub(super) config: Vec<u8>,
    pub(super) signature: Signature,
    pub(super) file: Vec<u8>,
}

#[async_trait]
impl NativeServerPublicationVerifier for FixturePublicationVerifier {
    async fn verify(
        &self,
        command: &NativeServerPublicationCommand,
        authority: &NativeServerPublicationAuthority,
    ) -> Result<NativeServerPublicationVerification, NativeServerPublicationError> {
        let inventory =
            crate::verify_native_server_inventory(&command.artifact, &self.manifest, &self.config)
                .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        if command.artifact != reference(&self.manifest)
            || command.signature != reference(&self.signature.to_bytes())
            || self
                .key
                .verify_strict(
                    &crate::native_server_signature_payload(&command.artifact)?,
                    &self.signature,
                )
                .is_err()
            || inventory.files[0].digest != sha256_digest(&self.file)
            || inventory.files[0].bytes != self.file.len() as u64
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        Ok(NativeServerPublicationVerification {
            artifact: command.artifact.clone(),
            signature: command.signature.clone(),
            policy_revision: authority.policy_revision.clone(),
            signer_identity: sha256_digest(self.key.as_bytes()),
            signature_verified: true,
            manifest_bytes: self.manifest.clone(),
            config_bytes: self.config.clone(),
            verified_files: inventory.files,
        })
    }
}

#[derive(Clone)]
pub(super) struct Review {
    pub(super) authority: NativeReleaseQualificationAuthority,
    pub(super) live: Arc<AtomicBool>,
    pub(super) actor: Uuid,
    pub(super) admission_live: Arc<AtomicBool>,
    pub(super) publication_live: Arc<AtomicBool>,
}
#[async_trait]
impl NativeReleaseQualificationAuthorizer for Review {
    async fn authorize_qualification(
        &self,
        _: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        if !self.live.load(Ordering::SeqCst) || self.actor != command.context.actor_id {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        Ok(self.authority.clone())
    }
}

#[async_trait]
impl NativeReleaseAdmissionAuthorizer for Review {
    async fn authorize_admission(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeReleaseAdmissionCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        if !self.admission_live.load(Ordering::SeqCst) {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        self.authorize_qualification(tx, &command.qualification)
            .await
    }
}

#[async_trait]
impl NativeReleaseBundlePublicationAuthorizer for Review {
    async fn authorize_bundle_publication(
        &self,
        tx: &DatabaseTransaction,
        command: &NativeReleaseQualificationCommand,
    ) -> Result<NativeReleaseQualificationAuthority, NativeServerPublicationError> {
        if !self.publication_live.load(Ordering::SeqCst) {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        self.authorize_qualification(tx, command).await
    }
}

#[derive(Clone)]
pub(super) struct SignedDocument {
    bytes: Vec<u8>,
    signature: Signature,
}

impl SignedDocument {
    pub(super) fn new(bytes: Vec<u8>, key: &SigningKey) -> Self {
        let signature =
            key.sign(&crate::native_server_signature_payload(&reference(&bytes)).unwrap());
        Self { bytes, signature }
    }
    pub(super) fn artifact(&self) -> OciArtifactReference {
        reference(&self.bytes)
    }
    pub(super) fn signature_ref(&self) -> OciArtifactReference {
        reference(&self.signature.to_bytes())
    }
    fn verify(
        &self,
        key: &VerifyingKey,
        artifact: &OciArtifactReference,
        signature: &OciArtifactReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        if &self.artifact() != artifact
            || &self.signature_ref() != signature
            || key
                .verify_strict(
                    &crate::native_server_signature_payload(artifact)?,
                    &self.signature,
                )
                .is_err()
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        Ok(self.bytes.clone())
    }
}

#[derive(Clone)]
pub(super) struct FixtureEvidenceVerifier {
    pub(super) key: VerifyingKey,
    pub(super) build: SignedDocument,
    pub(super) tests: SignedDocument,
    pub(super) calls: Arc<AtomicUsize>,
    pub(super) live: Arc<AtomicBool>,
    pub(super) revoke: Arc<AtomicBool>,
    pub(super) bundle: Option<SignedDocument>,
    pub(super) admission_live: Arc<AtomicBool>,
    pub(super) revoke_bundle: Arc<AtomicBool>,
    pub(super) publication_live: Arc<AtomicBool>,
    pub(super) revoke_publication: Arc<AtomicBool>,
}

#[async_trait]
impl NativeReleaseEvidenceVerifier for FixtureEvidenceVerifier {
    async fn verify_evidence(
        &self,
        receipt: &NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        _: &BuildExecutionPlan,
        build: &NativeServerBuildEvidenceReference,
        tests: &NativeReleaseTestEvidenceReference,
    ) -> Result<NativeReleaseEvidenceDocuments, NativeServerPublicationError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(&receipt.authority, authority);
        if self.revoke.swap(false, Ordering::SeqCst) {
            self.live.store(false, Ordering::SeqCst);
        }
        if self.revoke_publication.swap(false, Ordering::SeqCst) {
            self.publication_live.store(false, Ordering::SeqCst);
        }
        Ok(NativeReleaseEvidenceDocuments {
            build: self
                .build
                .verify(&self.key, &build.artifact, &build.signature)?,
            tests: self
                .tests
                .verify(&self.key, &tests.artifact, &tests.signature)?,
        })
    }
}

#[async_trait]
impl NativeReleaseBundleVerifier for FixtureEvidenceVerifier {
    async fn verify_bundle(
        &self,
        _: &NativeServerPublicationReceipt,
        _: &NativeServerPublicationAuthority,
        bundle: &NativeReleaseBundleReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        if self.revoke_bundle.swap(false, Ordering::SeqCst) {
            self.admission_live.store(false, Ordering::SeqCst);
        }
        self.bundle
            .as_ref()
            .ok_or(NativeServerPublicationError::VerificationRejected)?
            .verify(&self.key, &bundle.artifact, &bundle.signature)
    }
}

pub(super) fn input(
    name: &str,
    source: &str,
    checksum: Option<String>,
    features: Vec<String>,
) -> NativeBuildInputPolicyEntry {
    NativeBuildInputPolicyEntry {
        name: name.into(),
        version: "0.1.0".into(),
        source: source.into(),
        checksum,
        features,
    }
}

pub(super) fn build_document(
    receipt: &NativeServerPublicationReceipt,
    plan: &BuildExecutionPlan,
    entries: &[NativeBuildInputPolicyEntry],
) -> Vec<u8> {
    let id = &receipt.inventory.identity;
    let server = &receipt.command.artifact;
    let signature = &receipt.command.signature;
    let bare = |s: &str| s.strip_prefix("sha256:").unwrap().to_owned();
    let file = &receipt.inventory.files[0];
    let transcript = sha256_digest(b"fixture compiler transcript");
    let components = entries.iter().map(|entry| {
        let mut component = json!({
            "type":"library", "name":entry.name, "version":entry.version,
            "bom-ref":sha256_digest(format!("{}\0{}\0{}", entry.name, entry.version, entry.source).as_bytes()),
            "properties":[
                {"name":"rustok:cargo:source","value":entry.source},
                {"name":"rustok:cargo:observed_features","value":entry.features.join(",")}
            ]
        });
        if let Some(checksum) = &entry.checksum {
            component["hashes"] = json!([{"alg":"SHA-256","content":bare(checksum)}]);
        }
        component
    }).collect::<Vec<_>>();
    serde_json::to_vec(&json!({
        "contract":"rustok.native-server.build-evidence", "server":server, "server_signature":signature,
        "sbom":{
            "bomFormat":"CycloneDX", "specVersion":"1.6",
            "metadata":{"component":{"name":"rustok-server","bom-ref":server.digest,"hashes":[{"alg":"SHA-256","content":bare(&file.digest)}]},
                "properties":[
                    {"name":"rustok:scope","value":"observed-cargo-build-inputs"},
                    {"name":"rustok:source_lock_digest","value":id.source_lock_digest},
                    {"name":"rustok:compiler_transcript_digest","value":transcript}
                ]},
            "components":components
        },
        "provenance":{
            "_type":"https://in-toto.io/Statement/v1","predicateType":"https://slsa.dev/provenance/v1",
            "subject":[{"name":server.canonical(),"digest":{"sha256":bare(&server.digest)}},{"name":"rustok-server","digest":{"sha256":bare(&file.digest)}}],
            "predicate":{
                "buildDefinition":{
                    "buildType":"https://rustok.dev/build-types/native-candidate-server",
                    "externalParameters":{"identity":id,"shipped_files":receipt.inventory.files,"cargo_args":crate::native_server_build_cargo_args(plan,&id.target).unwrap()},
                    "internalParameters":{"server_signature":signature,"compiler_transcript_digest":transcript},
                    "resolvedDependencies":[
                        {"uri":"rustok:reviewed-source-cas","digest":{"sha256":bare(&id.binding.platform_source_digest)}},
                        {"uri":"rustok:reviewed-overlay-cas","digest":{"sha256":bare(&id.overlay_digest)}},
                        {"uri":"rustok:reviewed-cargo-lock","digest":{"sha256":bare(&id.source_lock_digest)}}
                    ]
                },
                "runDetails":{
                    "builder":{"id":format!("rustok:native-worker:{}",id.worker_id)},
                    "metadata":{"invocationId":id.lease_id.to_string()},
                    "byproducts":[{"name":"bounded-cargo-json-transcript","digest":{"sha256":bare(&transcript)}}]
                }
            }
        }
    })).unwrap()
}

pub(super) fn test_document(
    receipt: &NativeServerPublicationReceipt,
    plan: &BuildExecutionPlan,
    build: NativeServerBuildEvidenceReference,
) -> Vec<u8> {
    let cases = crate::native_release_test_cases(plan).unwrap();
    let count = cases.len();
    let transcript = format!(
        "running {count} tests\n{}\ntest result: ok. {count} passed; 0 failed; 0 ignored; 0 measured; 1 filtered out; finished in 0.01s\n",
        cases
            .iter()
            .map(|name| format!("test {name} ... ok"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let nonce = Uuid::new_v4();
    NativeReleaseTestEvidence::new(
        receipt.command.artifact.clone(),
        receipt.command.signature.clone(),
        build,
        receipt.inventory.clone(),
        plan,
        nonce,
        rustok_runtime::NativeStartupProbeResponse {
            nonce,
            composition_revision: "rustok-distribution@fixture".into(),
            composition_hash: "a".repeat(64),
        },
        transcript,
    )
    .unwrap()
    .encode()
    .unwrap()
}
