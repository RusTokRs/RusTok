//! Local cryptographic fixtures, not production OCI or test execution.
use super::*;
use ed25519_dalek::{Signature, Signer, SigningKey};
use rustok_build::BuildExecutionPlan;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Notify;

pub(super) fn reference(bytes: &[u8]) -> OciArtifactReference {
    OciArtifactReference {
        registry: "registry.fixture.invalid".into(),
        repository: "native/transport".into(),
        digest: sha2_local::digest(bytes),
    }
}
#[derive(Clone)]
pub(super) struct SignedDocument {
    bytes: Vec<u8>,
    manifest: Option<Vec<u8>>,
    signature: Signature,
}
impl SignedDocument {
    pub(super) fn new(bytes: Vec<u8>, key: &SigningKey) -> Self {
        let signature = key.sign(&native_server_signature_payload(&reference(&bytes)).unwrap());
        Self {
            bytes,
            manifest: None,
            signature,
        }
    }
    fn new_referrer(bytes: Vec<u8>, server_manifest: &[u8], media: &str, key: &SigningKey) -> Self {
        // A local OCI-shaped manifest is distinct from the layer it points
        // to. Sign the real manifest digest and check the exact layer below,
        // rather than letting a fixture collapse payload and manifest IDs.
        let manifest = serde_json::to_vec(&json!({
            "schemaVersion": 2,
            "mediaType": "application/vnd.oci.image.manifest.v1+json",
            "artifactType": media,
            "config": {"mediaType":"application/vnd.oci.empty.v1+json","digest":sha2_local::digest(b"{}"),"size":2},
            "subject": {"mediaType":"application/vnd.oci.image.manifest.v1+json","digest":sha2_local::digest(server_manifest),"size":server_manifest.len()},
            "layers": [{"mediaType":media,"digest":sha2_local::digest(&bytes),"size":bytes.len()}],
        })).unwrap();
        let signature = key.sign(&native_server_signature_payload(&reference(&manifest)).unwrap());
        Self {
            bytes,
            manifest: Some(manifest),
            signature,
        }
    }
    pub(super) fn artifact(&self) -> OciArtifactReference {
        reference(self.manifest.as_deref().unwrap_or(&self.bytes))
    }
    pub(super) fn signature_ref(&self) -> OciArtifactReference {
        reference(&self.signature.to_bytes())
    }
    fn verify(
        &self,
        key: &SigningKey,
        artifact: &OciArtifactReference,
        signature: &OciArtifactReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        if &self.artifact() != artifact
            || &self.signature_ref() != signature
            || key
                .verifying_key()
                .verify_strict(&native_server_signature_payload(artifact)?, &self.signature)
                .is_err()
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        if let Some(bytes) = &self.manifest {
            let manifest: serde_json::Value = serde_json::from_slice(bytes)
                .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
            if manifest["layers"][0]["digest"] != sha2_local::digest(&self.bytes)
                || manifest["layers"][0]["size"] != self.bytes.len()
            {
                return Err(NativeServerPublicationError::VerificationRejected);
            }
        }
        Ok(self.bytes.clone())
    }
}
struct ServerDoc {
    manifest: SignedDocument,
    config: Vec<u8>,
    file: Vec<u8>,
    iggy: Option<Vec<u8>>,
}
pub(super) struct Verifier {
    pub(super) key: SigningKey,
    server: Mutex<Option<ServerDoc>>,
    docs: Mutex<HashMap<String, SignedDocument>>,
    pub(super) stall: AtomicBool,
    pub(super) entered: Arc<Notify>,
    pub(super) resume: Notify,
}
impl Verifier {
    pub(super) fn new() -> Self {
        Self {
            key: SigningKey::from_bytes(&[42; 32]),
            server: Mutex::new(None),
            docs: Mutex::new(HashMap::new()),
            stall: AtomicBool::new(false),
            entered: Arc::new(Notify::new()),
            resume: Notify::new(),
        }
    }
    pub(super) fn replace_server_file(&self, file: Vec<u8>) -> Vec<u8> {
        std::mem::replace(
            &mut self.server.lock().unwrap().as_mut().unwrap().file,
            file,
        )
    }
    pub(super) fn replace_iggy_file(&self, file: Vec<u8>) -> Vec<u8> {
        std::mem::replace(
            self.server
                .lock()
                .unwrap()
                .as_mut()
                .unwrap()
                .iggy
                .as_mut()
                .unwrap(),
            file,
        )
    }
    pub(super) fn create_server(
        &self,
        descriptor: &NativeCandidateWorkDescriptor,
        request: NativeCandidateLeaseRequest,
        include_iggy: bool,
    ) -> (
        NativeServerPublicationCommand,
        NativeServerPublicationAuthority,
        NativeServerInventory,
    ) {
        let file = FIXTURE_SERVER.to_vec();
        let id = NativeServerBuildIdentity {
            binding: descriptor.binding.clone(),
            overlay_digest: descriptor.overlay_digest.clone(),
            lease_id: descriptor.lease.lease_id,
            worker_id: descriptor.lease.worker_id,
            target: descriptor.execution_plan.cargo_target.clone().unwrap(),
            source_lock_digest: sha2_local::digest(b"lock"),
            toolchain_digest: sha2_local::digest(b"toolchain"),
            publisher_config_digest: sha2_local::digest(b"publisher"),
            admin_assets_digest: None,
        };
        let iggy = include_iggy.then(|| b"fixture iggy bytes".to_vec());
        let mut files = vec![NativeServerFile {
            name: "rustok-server".into(),
            media_type: NATIVE_SERVER_LAYER_MEDIA_TYPE.into(),
            digest: sha2_local::digest(&file),
            bytes: file.len() as u64,
            mode: 0o755,
        }];
        if let Some(data) = &iggy {
            files.push(NativeServerFile {
                name: "iggy-server".into(),
                media_type: NATIVE_IGGY_LAYER_MEDIA_TYPE.into(),
                digest: sha2_local::digest(data),
                bytes: data.len() as u64,
                mode: 0o755,
            });
        }
        let inventory = NativeServerInventory::new(id.clone(), files).unwrap();
        let config = inventory.encode().unwrap();
        let manifest=serde_json::to_vec(&json!({
            "schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","artifactType":NATIVE_SERVER_LAYER_MEDIA_TYPE,
            "config":{"mediaType":NATIVE_SERVER_CONFIG_MEDIA_TYPE,"digest":sha2_local::digest(&config),"size":config.len()},
            "layers":inventory.files.iter().map(|file| json!({"mediaType":file.media_type,"digest":file.digest,"size":file.bytes})).collect::<Vec<_>>()
        })).unwrap();
        let manifest = SignedDocument::new(manifest, &self.key);
        let command = NativeServerPublicationCommand {
            attempt_id: uuid::Uuid::new_v4(),
            publication_id: Uuid::new_v4(),
            lease_request: request,
            lease_id: descriptor.lease.lease_id,
            artifact: manifest.artifact(),
            signature: manifest.signature_ref(),
            policy_revision: "fixture-server-policy".into(),
        };
        let authority = NativeServerPublicationAuthority {
            worker_id: descriptor.lease.worker_id,
            policy_revision: command.policy_revision.clone(),
            target: id.target,
            source_lock_digest: id.source_lock_digest,
            toolchain_digest: id.toolchain_digest,
            publisher_config_digest: id.publisher_config_digest,
            registry: command.artifact.registry.clone(),
            repository: command.artifact.repository.clone(),
            signer_identity: sha2_local::digest(self.key.verifying_key().as_bytes()),
            include_iggy,
        };
        *self.server.lock().unwrap() = Some(ServerDoc {
            manifest,
            config,
            file,
            iggy,
        });
        (command, authority, inventory)
    }
    pub(super) fn sign(&self, bytes: Vec<u8>) -> (OciArtifactReference, OciArtifactReference) {
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let media = match value["contract"].as_str().unwrap() {
            "rustok.native-server.build-evidence" => NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE,
            "rustok.native-server.release-test-evidence" => NATIVE_RELEASE_TEST_EVIDENCE_MEDIA_TYPE,
            "rustok.native-server.release-bundle" => NATIVE_RELEASE_BUNDLE_MEDIA_TYPE,
            _ => panic!("unsupported native signed fixture"),
        };
        let doc = {
            let server = self.server.lock().unwrap();
            SignedDocument::new_referrer(
                bytes,
                &server.as_ref().unwrap().manifest.bytes,
                media,
                &self.key,
            )
        };
        let artifact = doc.artifact();
        let signature = doc.signature_ref();
        self.docs
            .lock()
            .unwrap()
            .insert(artifact.digest.clone(), doc);
        (artifact, signature)
    }
    fn doc(
        &self,
        artifact: &OciArtifactReference,
        signature: &OciArtifactReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        self.docs
            .lock()
            .unwrap()
            .get(&artifact.digest)
            .ok_or(NativeServerPublicationError::VerificationRejected)?
            .verify(&self.key, artifact, signature)
    }
}
#[async_trait]
impl NativeServerPublicationVerifier for Verifier {
    async fn verify(
        &self,
        command: &NativeServerPublicationCommand,
        authority: &NativeServerPublicationAuthority,
    ) -> Result<NativeServerPublicationVerification, NativeServerPublicationError> {
        let server = self.server.lock().unwrap();
        let server = server
            .as_ref()
            .ok_or(NativeServerPublicationError::VerificationRejected)?;
        let manifest = server
            .manifest
            .verify(&self.key, &command.artifact, &command.signature)?;
        let inventory =
            verify_native_server_inventory(&command.artifact, &manifest, &server.config)
                .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        if inventory.files[0].digest != sha2_local::digest(&server.file)
            || inventory.files[0].bytes != server.file.len() as u64
            || server.iggy.as_ref().is_some_and(|bytes| {
                inventory.files.get(1).is_none_or(|file| {
                    file.digest != sha2_local::digest(bytes) || file.bytes != bytes.len() as u64
                })
            })
            || inventory.files.len() != 1 + usize::from(server.iggy.is_some())
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        Ok(NativeServerPublicationVerification {
            artifact: command.artifact.clone(),
            signature: command.signature.clone(),
            policy_revision: authority.policy_revision.clone(),
            signer_identity: sha2_local::digest(self.key.verifying_key().as_bytes()),
            signature_verified: true,
            manifest_bytes: manifest,
            config_bytes: server.config.clone(),
            verified_files: inventory.files,
        })
    }
}
#[async_trait]
impl NativeReleaseExecutableReader for Verifier {
    async fn read_executable(
        &self,
        artifact: &OciArtifactReference,
        file: &NativeServerFile,
    ) -> Result<
        futures_util::stream::BoxStream<
            'static,
            Result<bytes::Bytes, NativeServerPublicationError>,
        >,
        NativeServerPublicationError,
    > {
        use futures_util::StreamExt;
        let data = {
            let server = self.server.lock().unwrap();
            let server = server
                .as_ref()
                .ok_or(NativeServerPublicationError::VerificationRejected)?;
            assert_eq!(&server.manifest.artifact(), artifact);
            let inventory =
                verify_native_server_inventory(artifact, &server.manifest.bytes, &server.config)
                    .unwrap();
            assert!(inventory.files.contains(file));
            if file.name == "rustok-server" {
                server.file.clone()
            } else {
                server.iggy.clone().unwrap()
            }
        };
        let stalled = self.stall.swap(false, Ordering::SeqCst);
        let entered = self.entered.clone();
        // Split the actual fixture bytes to exercise bounded incremental I/O.
        // When requested, stall forever only after the first chunk has been
        // consumed. The test cannot accidentally unblock the transfer.
        let chunks = data
            .chunks(4)
            .map(|chunk| Ok(bytes::Bytes::copy_from_slice(chunk)))
            .collect::<Vec<_>>();
        Ok(futures_util::stream::iter(chunks)
            .enumerate()
            .then(move |(index, chunk)| {
                let entered = entered.clone();
                async move {
                    if stalled && index == 1 {
                        entered.notify_one();
                        std::future::pending::<()>().await;
                    }
                    chunk
                }
            })
            .boxed())
    }
}
#[async_trait]
impl NativeReleaseEvidenceVerifier for Verifier {
    async fn verify_evidence(
        &self,
        receipt: &NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        _: &BuildExecutionPlan,
        build: &NativeServerBuildEvidenceReference,
        tests: &NativeReleaseTestEvidenceReference,
    ) -> Result<NativeReleaseEvidenceDocuments, NativeServerPublicationError> {
        assert_eq!(&receipt.authority, authority);
        if self.stall.swap(false, Ordering::SeqCst) {
            self.entered.notify_one();
            self.resume.notified().await;
        }
        Ok(NativeReleaseEvidenceDocuments {
            build: self.doc(&build.artifact, &build.signature)?,
            tests: self.doc(&tests.artifact, &tests.signature)?,
        })
    }
}
#[async_trait]
impl NativeReleaseBundleVerifier for Verifier {
    async fn verify_bundle(
        &self,
        _: &NativeServerPublicationReceipt,
        _: &NativeServerPublicationAuthority,
        bundle: &NativeReleaseBundleReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        self.doc(&bundle.artifact, &bundle.signature)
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
    let transcript = sha2_local::digest(b"fixture compiler transcript");
    let components = entries.iter().map(|entry| {
        let mut component = json!({
            "type":"library", "name":entry.name, "version":entry.version,
            "bom-ref":sha2_local::digest(format!("{}\0{}\0{}", entry.name, entry.version, entry.source).as_bytes()),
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
                    "externalParameters":{"identity":id,"shipped_files":receipt.inventory.files,"cargo_args":rustok_modules::native_server_build_cargo_args(plan,&id.target).unwrap()},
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
    let cases = rustok_modules::native_release_test_cases(plan).unwrap();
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
        serde_json::from_value(json!({"nonce":nonce,"composition_revision":"rustok-distribution@fixture","composition_hash":"a".repeat(64)})).unwrap(),
        transcript,
    )
    .unwrap()
    .encode()
    .unwrap()
}

pub(super) const FIXTURE_SERVER: &[u8] = br#"#!/bin/sh
[ "$1" = native-startup-probe ] || exit 7
printf started > started
/bin/sleep 2
printf '{"nonce":"%s","composition_revision":"rustok-distribution@fixture","composition_hash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}' "$2"
"#;
