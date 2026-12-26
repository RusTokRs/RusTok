//! Shared signed OCI inventory for the native candidate server. Signature
//! verification and serving admission are deliberately separate boundaries.
use rustok_build::NativeCandidateOverlayBinding;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::{
    OciArtifactReference,
    trust::{is_sha256_digest, sha256_digest},
};

pub const NATIVE_SERVER_CONFIG_MEDIA_TYPE: &str =
    "application/vnd.rustok.native-server.config+json";
pub const NATIVE_SERVER_LAYER_MEDIA_TYPE: &str = "application/vnd.rustok.native-server.executable";
pub const NATIVE_IGGY_LAYER_MEDIA_TYPE: &str =
    "application/vnd.rustok.native-server.iggy-executable";
const NATIVE_SERVER_CONTRACT: &str = "rustok.native-server.files";
const OCI_IMAGE_MEDIA_TYPE: &str = "application/vnd.oci.image.manifest.v1+json";
const MAX_METADATA_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerBuildIdentity {
    pub binding: NativeCandidateOverlayBinding,
    pub overlay_digest: String,
    pub lease_id: Uuid,
    pub worker_id: Uuid,
    pub source_lock_digest: String,
    pub toolchain_digest: String,
    pub publisher_config_digest: String,
    pub target: String,
    pub admin_assets_digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerFile {
    pub name: String,
    pub media_type: String,
    pub digest: String,
    pub bytes: u64,
    pub mode: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeServerInventory {
    contract: String,
    pub identity: NativeServerBuildIdentity,
    pub files: Vec<NativeServerFile>,
}

#[derive(Debug, Error)]
pub enum NativeServerInventoryError {
    #[error("native server inventory fields or identity are invalid")]
    InvalidInventory,
    #[error("native server OCI metadata differs from the signed digest or file inventory")]
    InvalidManifest,
}

fn bare_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl NativeServerInventory {
    pub fn new(
        identity: NativeServerBuildIdentity,
        files: Vec<NativeServerFile>,
    ) -> Result<Self, NativeServerInventoryError> {
        let inventory = Self {
            contract: NATIVE_SERVER_CONTRACT.into(),
            identity,
            files,
        };
        inventory.validate()?;
        Ok(inventory)
    }

    pub fn validate(&self) -> Result<(), NativeServerInventoryError> {
        let id = &self.identity;
        let candidate = &id.binding.candidate;
        if self.contract != NATIVE_SERVER_CONTRACT
            || id.binding.build_id.is_nil()
            || id.lease_id.is_nil()
            || id.worker_id.is_nil()
            || candidate.base_revision <= 0
            || ![
                &candidate.base_manifest_hash,
                &candidate.target_manifest_hash,
                &id.binding.request_hash,
                &id.binding.manifest_sha256,
            ]
            .iter()
            .all(|v| bare_hash(v))
            || ![
                &id.binding.platform_source_digest,
                &id.overlay_digest,
                &id.source_lock_digest,
                &id.toolchain_digest,
                &id.publisher_config_digest,
            ]
            .iter()
            .all(|v| is_sha256_digest(v))
            || id
                .admin_assets_digest
                .as_deref()
                .is_some_and(|v| !is_sha256_digest(v))
            || !matches!(
                id.target.as_str(),
                "x86_64-unknown-linux-gnu" | "aarch64-unknown-linux-gnu"
            )
            || !(1..=2).contains(&self.files.len())
        {
            return Err(NativeServerInventoryError::InvalidInventory);
        }
        let mut remaining = rustok_runtime::MAX_DEPLOYMENT_ARTIFACT_BYTES;
        for (index, file) in self.files.iter().enumerate() {
            let (name, media) = if index == 0 {
                ("rustok-server", NATIVE_SERVER_LAYER_MEDIA_TYPE)
            } else {
                ("iggy-server", NATIVE_IGGY_LAYER_MEDIA_TYPE)
            };
            if file.name != name
                || file.media_type != media
                || file.mode != 0o755
                || !is_sha256_digest(&file.digest)
                || file.bytes == 0
                || file.bytes > remaining
            {
                return Err(NativeServerInventoryError::InvalidInventory);
            }
            remaining -= file.bytes;
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, NativeServerInventoryError> {
        self.validate()?;
        serde_json::to_vec(self).map_err(|_| NativeServerInventoryError::InvalidInventory)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OciManifest {
    schema_version: u32,
    media_type: String,
    artifact_type: String,
    config: OciDescriptor,
    layers: Vec<OciDescriptor>,
    annotations: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OciDescriptor {
    media_type: String,
    digest: String,
    size: u64,
    urls: Option<Vec<String>>,
    annotations: Option<std::collections::BTreeMap<String, String>>,
}

impl OciDescriptor {
    fn matches(&self, media: &str, digest: &str, bytes: u64) -> bool {
        self.media_type == media
            && self.digest == digest
            && self.size == bytes
            && self.urls.is_none()
            && self.annotations.is_none()
    }
}

/// Verify the exact digest-pinned OCI manifest and its config against the
/// publisher's closed layer inventory. This does NOT prove a signature or the
/// downloaded executable bytes. The latter must be checked at materialization.
pub fn verify_native_server_inventory(
    artifact: &OciArtifactReference,
    manifest_bytes: &[u8],
    config_bytes: &[u8],
) -> Result<NativeServerInventory, NativeServerInventoryError> {
    let invalid = || NativeServerInventoryError::InvalidManifest;
    if artifact.validate().is_err()
        || manifest_bytes.len() > MAX_METADATA_BYTES
        || config_bytes.len() > MAX_METADATA_BYTES
        || sha256_digest(manifest_bytes) != artifact.digest
    {
        return Err(invalid());
    }
    let manifest: OciManifest = serde_json::from_slice(manifest_bytes).map_err(|_| invalid())?;
    let inventory: NativeServerInventory =
        serde_json::from_slice(config_bytes).map_err(|_| invalid())?;
    inventory.validate()?;
    if manifest.schema_version != 2
        || manifest.media_type != OCI_IMAGE_MEDIA_TYPE
        || manifest.artifact_type != NATIVE_SERVER_LAYER_MEDIA_TYPE
        || manifest.annotations.is_some()
        || !manifest.config.matches(
            NATIVE_SERVER_CONFIG_MEDIA_TYPE,
            &sha256_digest(config_bytes),
            config_bytes.len() as u64,
        )
        || manifest.layers.len() != inventory.files.len()
        || manifest
            .layers
            .iter()
            .zip(&inventory.files)
            .any(|(layer, file)| !layer.matches(&file.media_type, &file.digest, file.bytes))
    {
        return Err(invalid());
    }
    Ok(inventory)
}
