//! Canonical native server signing subject and exact OCI signature referrer.
//! A bundle is not a trust verdict: the isolated verifier must verify it
//! with the independently selected key and transparency policy.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{
    NativeServerPublicationError, OciArtifactReference,
    trust::{is_sha256_digest, sha256_digest},
};

pub const NATIVE_SERVER_SIGNATURE_MEDIA_TYPE: &str =
    "application/vnd.rustok.native-server.signature.bundle+json";
pub const MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES: u64 = 1024 * 1024;
const OCI_IMAGE_MEDIA_TYPE: &str = "application/vnd.oci.image.manifest.v1+json";
const EMPTY_CONFIG_MEDIA_TYPE: &str = "application/vnd.oci.empty.v1+json";
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
// External Sigstore protobuf bundle media type, not a RusToK format version.
const SIGSTORE_BUNDLE_MEDIA_TYPE: &str = "application/vnd.dev.sigstore.bundle.v0.3+json";

pub fn native_server_signature_payload(
    artifact: &OciArtifactReference,
) -> Result<Vec<u8>, NativeServerPublicationError> {
    artifact
        .validate()
        .map_err(|_| NativeServerPublicationError::InvalidCommand)?;
    // Include the repository as well as the digest; a signature copied to
    // another repository cannot authorize that other native publication.
    Ok(format!("rustok.native-server.signature\n{}\n", artifact.canonical()).into_bytes())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Bundle {
    media_type: String,
    verification_material: KeyedVerificationMaterial,
    message_signature: MessageSignature,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KeyedVerificationMaterial {
    public_key: PublicKeyHint,
    tlog_entries: Option<Vec<serde_json::Value>>,
    timestamp_verification_data: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicKeyHint {
    hint: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MessageSignature {
    message_digest: MessageDigest,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageDigest {
    algorithm: String,
    digest: String,
}

/// Reject a legacy/keyless bundle or a bundle describing a different payload
/// before invoking the independently pinned Cosign binary. This does not
/// cryptographically verify the signature or the transparency proof.
pub fn validate_native_server_signature_bundle(
    artifact: &OciArtifactReference,
    bundle_bytes: &[u8],
) -> Result<(), NativeServerPublicationError> {
    let rejected = || NativeServerPublicationError::VerificationRejected;
    if bundle_bytes.is_empty()
        || bundle_bytes.len() as u64 > MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES
    {
        return Err(rejected());
    }
    let bundle: Bundle = serde_json::from_slice(bundle_bytes).map_err(|_| rejected())?;
    let expected = Sha256::digest(native_server_signature_payload(artifact)?);
    let message = &bundle.message_signature;
    let key = &bundle.verification_material;
    let _timestamp = &key.timestamp_verification_data;
    if bundle.media_type != SIGSTORE_BUNDLE_MEDIA_TYPE
        || key.public_key.hint.trim().is_empty()
        || key.public_key.hint.len() > 512
        || key.public_key.hint.chars().any(char::is_control)
        || key
            .tlog_entries
            .as_ref()
            .is_some_and(|entries| entries.len() > 32)
        || message.message_digest.algorithm != "SHA2_256"
        || STANDARD
            .decode(&message.message_digest.digest)
            .map_err(|_| rejected())?
            .as_slice()
            != expected.as_slice()
        || !STANDARD
            .decode(&message.signature)
            .is_ok_and(|signature| !signature.is_empty() && signature.len() <= 8192)
    {
        return Err(rejected());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReferrerManifest {
    schema_version: u8,
    media_type: String,
    artifact_type: String,
    config: Descriptor,
    layers: Vec<Descriptor>,
    subject: Descriptor,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Descriptor {
    media_type: String,
    digest: String,
    size: u64,
    urls: Option<Vec<String>>,
    annotations: Option<std::collections::BTreeMap<String, String>>,
}

impl Descriptor {
    fn is_exact(&self, media_type: &str, digest: &str, size: u64) -> bool {
        self.media_type == media_type
            && self.digest == digest
            && self.size == size
            && self.urls.is_none()
            && self.annotations.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeServerSignatureDescriptor {
    pub digest: String,
    pub bytes: u64,
}

/// Check the actual immutable OCI referrer, not a derived mutable tag.
pub fn native_server_signature_descriptor(
    artifact: &OciArtifactReference,
    signature: &OciArtifactReference,
    artifact_manifest: &[u8],
    signature_manifest: &[u8],
) -> Result<NativeServerSignatureDescriptor, NativeServerPublicationError> {
    native_server_referrer_descriptor(
        artifact,
        signature,
        artifact_manifest,
        signature_manifest,
        NATIVE_SERVER_SIGNATURE_MEDIA_TYPE,
        MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES,
    )
}

pub(crate) fn native_server_referrer_descriptor(
    artifact: &OciArtifactReference,
    signature: &OciArtifactReference,
    artifact_manifest: &[u8],
    signature_manifest: &[u8],
    media_type: &str,
    max_bytes: u64,
) -> Result<NativeServerSignatureDescriptor, NativeServerPublicationError> {
    let rejected = || NativeServerPublicationError::VerificationRejected;
    if artifact.validate().is_err()
        || signature.validate().is_err()
        || artifact.registry != signature.registry
        || artifact.repository != signature.repository
        || artifact.digest == signature.digest
        || artifact_manifest.len() > MAX_MANIFEST_BYTES
        || signature_manifest.len() > MAX_MANIFEST_BYTES
        || sha256_digest(artifact_manifest) != artifact.digest
        || sha256_digest(signature_manifest) != signature.digest
    {
        return Err(rejected());
    }
    let manifest: ReferrerManifest =
        serde_json::from_slice(signature_manifest).map_err(|_| rejected())?;
    let [layer] = manifest.layers.as_slice() else {
        return Err(rejected());
    };
    if manifest.schema_version != 2
        || manifest.media_type != OCI_IMAGE_MEDIA_TYPE
        || manifest.artifact_type != media_type
        || !manifest.subject.is_exact(
            OCI_IMAGE_MEDIA_TYPE,
            &artifact.digest,
            artifact_manifest.len() as u64,
        )
        || !manifest
            .config
            .is_exact(EMPTY_CONFIG_MEDIA_TYPE, &sha256_digest(b"{}"), 2)
        || layer.media_type != media_type
        || layer.urls.is_some()
        || layer.annotations.is_some()
        || !is_sha256_digest(&layer.digest)
        || !(1..=max_bytes).contains(&layer.size)
    {
        return Err(rejected());
    }
    Ok(NativeServerSignatureDescriptor {
        digest: layer.digest.clone(),
        bytes: layer.size,
    })
}

impl NativeServerSignatureDescriptor {
    pub fn verify_bundle(
        &self,
        artifact: &OciArtifactReference,
        bytes: &[u8],
    ) -> Result<(), NativeServerPublicationError> {
        if bytes.len() as u64 != self.bytes || sha256_digest(bytes) != self.digest {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        validate_native_server_signature_bundle(artifact, bytes)
    }
}
