//! Strict registry half of native-server publication verification.
//! The isolated signer-policy adapter must independently verify the exact
//! signature reference. Fetching an OCI manifest is not a signature decision.
use async_trait::async_trait;
use futures_util::StreamExt;
use oci_distribution::{manifest::OciImageManifest, secrets::RegistryAuth};
use std::time::Duration;

use crate::{
    NATIVE_SERVER_CONFIG_MEDIA_TYPE, NativeServerPublicationAuthority,
    NativeServerPublicationCommand, NativeServerPublicationError,
    NativeServerPublicationVerification, NativeServerPublicationVerifier, OciArtifactReference,
    oci_transport::{OciRegistryTransport, OciRegistryTransportPolicy, RegistryReference},
    trust::is_sha256_digest,
    verify_native_server_inventory,
};

const MAX_METADATA: u64 = 64 * 1024;
const VERIFICATION_TIMEOUT: Duration = Duration::from_secs(300);

pub struct NativeServerSignatureDecision {
    pub artifact: OciArtifactReference,
    pub signature: OciArtifactReference,
    pub policy_revision: String,
    pub signer_identity: String,
    pub verified: bool,
}

#[async_trait]
pub trait NativeServerSignatureVerifier: Send + Sync {
    /// Verify the immutable signature reference and its exact subject under
    /// independently configured trust material. A mutable signature tag or
    /// a signature over any other artifact cannot stand in for this receipt.
    async fn verify_signature(
        &self,
        command: &NativeServerPublicationCommand,
        authority: &NativeServerPublicationAuthority,
    ) -> Result<NativeServerSignatureDecision, NativeServerPublicationError>;
}

pub struct OciNativeServerPublicationVerifier<S> {
    client: OciRegistryTransport,
    auth: RegistryAuth,
    signer: S,
}

impl<S: NativeServerSignatureVerifier> OciNativeServerPublicationVerifier<S> {
    pub fn strict(auth: RegistryAuth, signer: S) -> Result<Self, NativeServerPublicationError> {
        let client = OciRegistryTransport::with_policy(OciRegistryTransportPolicy::strict())
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
        Ok(Self {
            client,
            auth,
            signer,
        })
    }

    async fn read_metadata(
        &self,
        artifact: &OciArtifactReference,
    ) -> Result<(Vec<u8>, Vec<u8>), NativeServerPublicationError> {
        artifact
            .validate()
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        let reference = RegistryReference::new(
            artifact.registry.clone(),
            artifact.repository.clone(),
            artifact.digest.clone(),
        )
        .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        let (manifest_bytes, digest) = self
            .client
            .pull_manifest(&reference, &self.auth)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
        if digest != artifact.digest || manifest_bytes.len() as u64 > MAX_METADATA {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        let manifest: OciImageManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        let config = manifest.config;
        if config.media_type != NATIVE_SERVER_CONFIG_MEDIA_TYPE
            || !(1..=MAX_METADATA as i64).contains(&config.size)
            || !is_sha256_digest(&config.digest)
            || config.urls.is_some()
            || config.annotations.is_some()
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        let mut stream = self
            .client
            .pull_blob_stream(&reference, &config.digest, &self.auth)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
        let mut bytes = Vec::with_capacity(config.size as usize);
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
            if bytes.len().saturating_add(chunk.len()) > config.size as usize {
                return Err(NativeServerPublicationError::VerificationRejected);
            }
            bytes.extend_from_slice(&chunk);
        }
        // Validate the raw digest-pinned manifest + config before delivery.
        // Layers remain unopened; the deployment reader must hash their bytes.
        verify_native_server_inventory(artifact, &manifest_bytes, &bytes)
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        Ok((manifest_bytes, bytes))
    }
}

#[async_trait]
impl<S: NativeServerSignatureVerifier> NativeServerPublicationVerifier
    for OciNativeServerPublicationVerifier<S>
{
    async fn verify(
        &self,
        command: &NativeServerPublicationCommand,
        authority: &NativeServerPublicationAuthority,
    ) -> Result<NativeServerPublicationVerification, NativeServerPublicationError> {
        let operation = async {
            let signature = self.signer.verify_signature(command, authority).await?;
            if !signature.verified
                || signature.artifact != command.artifact
                || signature.signature != command.signature
                || signature.policy_revision != authority.policy_revision
                || signature.signer_identity != authority.signer_identity
            {
                return Err(NativeServerPublicationError::VerificationRejected);
            }
            let (manifest_bytes, config_bytes) = self.read_metadata(&command.artifact).await?;
            Ok(NativeServerPublicationVerification {
                artifact: signature.artifact,
                signature: signature.signature,
                policy_revision: signature.policy_revision,
                signer_identity: signature.signer_identity,
                signature_verified: true,
                manifest_bytes,
                config_bytes,
            })
        };
        tokio::time::timeout(VERIFICATION_TIMEOUT, operation)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?
    }
}

/// Reads the exact OCI signature bundle selected by the publication command.
/// Production implementation never discovers signatures via a mutable tag.
#[async_trait]
pub trait NativeServerSignatureBundleReader: Send + Sync {
    async fn read_bundle(
        &self,
        artifact: &OciArtifactReference,
        signature: &OciArtifactReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError>;
}

pub struct OciNativeServerSignatureBundleReader {
    client: OciRegistryTransport,
    auth: RegistryAuth,
}

impl OciNativeServerSignatureBundleReader {
    pub fn strict(auth: RegistryAuth) -> Result<Self, NativeServerPublicationError> {
        Ok(Self {
            client: OciRegistryTransport::with_policy(OciRegistryTransportPolicy::strict())
                .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?,
            auth,
        })
    }

    pub fn strict_anonymous() -> Result<Self, NativeServerPublicationError> {
        Self::strict(RegistryAuth::Anonymous)
    }

    async fn manifest(
        &self,
        reference: &OciArtifactReference,
    ) -> Result<(RegistryReference, Vec<u8>), NativeServerPublicationError> {
        reference
            .validate()
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        let target = RegistryReference::new(
            reference.registry.clone(),
            reference.repository.clone(),
            reference.digest.clone(),
        )
        .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        let (bytes, digest) = self
            .client
            .pull_manifest(&target, &self.auth)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
        if bytes.len() as u64 > MAX_METADATA || digest != reference.digest {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        Ok((target, bytes))
    }

    async fn blob(
        &self,
        reference: &RegistryReference,
        digest: &str,
        size: u64,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        if !(1..=crate::MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES).contains(&size) {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        let mut stream = self
            .client
            .pull_blob_stream(reference, digest, &self.auth)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
        let mut bytes = Vec::with_capacity(size as usize);
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
            if bytes.len().saturating_add(chunk.len()) > size as usize {
                return Err(NativeServerPublicationError::VerificationRejected);
            }
            bytes.extend_from_slice(&chunk);
        }
        if bytes.len() as u64 != size || crate::trust::sha256_digest(&bytes) != digest {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        Ok(bytes)
    }
}

#[async_trait]
impl NativeServerSignatureBundleReader for OciNativeServerSignatureBundleReader {
    async fn read_bundle(
        &self,
        artifact: &OciArtifactReference,
        signature: &OciArtifactReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        if artifact.registry != signature.registry || artifact.repository != signature.repository {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        let operation = async {
            let (_, artifact_manifest) = self.manifest(artifact).await?;
            let (reference, signature_manifest) = self.manifest(signature).await?;
            let descriptor = crate::native_server_signature_descriptor(
                artifact,
                signature,
                &artifact_manifest,
                &signature_manifest,
            )?;
            let empty = self
                .blob(&reference, &crate::trust::sha256_digest(b"{}"), 2)
                .await?;
            if empty != b"{}" {
                return Err(NativeServerPublicationError::VerificationRejected);
            }
            let bundle = self
                .blob(&reference, &descriptor.digest, descriptor.bytes)
                .await?;
            descriptor.verify_bundle(artifact, &bundle)?;
            Ok(bundle)
        };
        tokio::time::timeout(VERIFICATION_TIMEOUT, operation)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?
    }
}
