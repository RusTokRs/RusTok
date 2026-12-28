//! Strict registry half of native-server publication verification.
//! The isolated signer-policy adapter must independently verify the exact
//! signature reference. Fetching an OCI manifest is not a signature decision.
use async_trait::async_trait;
use futures_util::{Stream, StreamExt};
use oci_distribution::{manifest::OciImageManifest, secrets::RegistryAuth};
use sha2::{Digest, Sha256};
use std::time::Duration;

use crate::{
    NATIVE_SERVER_CONFIG_MEDIA_TYPE, NativeServerFile, NativeServerPublicationAuthority,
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
    layers: OciRegistryTransport,
    auth: RegistryAuth,
    signer: S,
}

impl<S: NativeServerSignatureVerifier> OciNativeServerPublicationVerifier<S> {
    pub fn strict(auth: RegistryAuth, signer: S) -> Result<Self, NativeServerPublicationError> {
        let client = OciRegistryTransport::with_policy(OciRegistryTransportPolicy::strict())
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
        // Metadata and executable bodies have distinct transfer budgets.
        // Keep the strict auth/egress policy and stream large artifacts instead
        // of permitting a large manifest allocation.
        let layers = OciRegistryTransport::with_policy(OciRegistryTransportPolicy {
            max_transfer_bytes: rustok_runtime::MAX_DEPLOYMENT_ARTIFACT_BYTES,
            max_decompressed_bytes: rustok_runtime::MAX_DEPLOYMENT_ARTIFACT_BYTES,
            ..OciRegistryTransportPolicy::strict()
        })
        .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
        Ok(Self {
            client,
            layers,
            auth,
            signer,
        })
    }

    /// Verify the separate signed build-evidence subject and its binding to
    /// an owner-read server receipt and plan. The caller provides current
    /// authorized policy; this checks evidence only, not release admission.
    pub async fn verify_build_evidence(
        &self,
        receipt: &crate::NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        plan: &rustok_build::BuildExecutionPlan,
        evidence: &crate::NativeServerBuildEvidenceReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        evidence.validate_for(&receipt.command.artifact, &receipt.command.signature)?;
        if authority != &receipt.authority {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let operation = async {
            let bytes = self
                .read_signed_server_referrer(
                    receipt,
                    authority,
                    &evidence.artifact,
                    &evidence.signature,
                    crate::NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE,
                    crate::MAX_NATIVE_SERVER_BUILD_EVIDENCE_BYTES,
                )
                .await?;
            crate::validate_native_server_build_evidence(receipt, plan, &bytes)?;
            Ok(bytes)
        };
        tokio::time::timeout(VERIFICATION_TIMEOUT, operation)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?
    }

    /// Independently verify both server-attached evidence subjects under the
    /// current owner authority and one bounded verification budget. This
    /// checks the exact successful code-contract coverage, not deployment
    /// topology, dependency policy or the release ledger.
    pub async fn verify_release_test_evidence(
        &self,
        receipt: &crate::NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        plan: &rustok_build::BuildExecutionPlan,
        build: &crate::NativeServerBuildEvidenceReference,
        tests: &crate::NativeReleaseTestEvidenceReference,
    ) -> Result<crate::NativeReleaseTestEvidence, NativeServerPublicationError> {
        let operation = async {
            let documents = self
                .read_release_documents(receipt, authority, build, tests)
                .await?;
            crate::validate_native_server_build_evidence(receipt, plan, &documents.build)?;
            crate::NativeReleaseTestEvidence::verify_for(&documents.tests, receipt, build, plan)
        };
        tokio::time::timeout(VERIFICATION_TIMEOUT, operation)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?
    }

    async fn read_release_documents(
        &self,
        receipt: &crate::NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        build: &crate::NativeServerBuildEvidenceReference,
        tests: &crate::NativeReleaseTestEvidenceReference,
    ) -> Result<crate::NativeReleaseEvidenceDocuments, NativeServerPublicationError> {
        tests.validate_for(&receipt.command.artifact, &receipt.command.signature, build)?;
        if authority != &receipt.authority {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let build = self
            .read_signed_server_referrer(
                receipt,
                authority,
                &build.artifact,
                &build.signature,
                crate::NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE,
                crate::MAX_NATIVE_SERVER_BUILD_EVIDENCE_BYTES,
            )
            .await?;
        let tests = self
            .read_signed_server_referrer(
                receipt,
                authority,
                &tests.artifact,
                &tests.signature,
                crate::NATIVE_RELEASE_TEST_EVIDENCE_MEDIA_TYPE,
                crate::MAX_NATIVE_RELEASE_TEST_EVIDENCE_BYTES,
            )
            .await?;
        Ok(crate::NativeReleaseEvidenceDocuments { build, tests })
    }

    async fn read_signed_server_referrer(
        &self,
        receipt: &crate::NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        artifact: &OciArtifactReference,
        signature: &OciArtifactReference,
        media_type: &str,
        max_bytes: u64,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        // The existing port verifies a precise OCI signature subject, not
        // another server publication or admission command.
        let mut subject = receipt.command.clone();
        subject.artifact = artifact.clone();
        subject.signature = signature.clone();
        let decision = self.signer.verify_signature(&subject, authority).await?;
        if !decision.verified
            || decision.artifact != subject.artifact
            || decision.signature != subject.signature
            || decision.policy_revision != authority.policy_revision
            || decision.signer_identity != authority.signer_identity
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        let reader = OciNativeServerSignatureBundleReader {
            client: self.client.clone(),
            auth: self.auth.clone(),
        };
        let (_, server_manifest) = reader.manifest(&receipt.command.artifact).await?;
        let (reference, evidence_manifest) = reader.manifest(artifact).await?;
        let descriptor = crate::native_server_signature::native_server_referrer_descriptor(
            &receipt.command.artifact,
            artifact,
            &server_manifest,
            &evidence_manifest,
            media_type,
            max_bytes,
        )?;
        let empty = reader
            .blob(&reference, &crate::trust::sha256_digest(b"{}"), 2, 2)
            .await?;
        if empty != b"{}" {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        reader
            .blob(&reference, &descriptor.digest, descriptor.bytes, max_bytes)
            .await
    }

    async fn read_verified_artifact(
        &self,
        artifact: &OciArtifactReference,
    ) -> Result<(Vec<u8>, Vec<u8>, Vec<NativeServerFile>), NativeServerPublicationError> {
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
        // A valid signature and descriptors are not evidence that the
        // registry actually holds the signed server and companion bytes.
        let inventory = verify_native_server_inventory(artifact, &manifest_bytes, &bytes)
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        for file in &inventory.files {
            let stream = self
                .layers
                .pull_blob_stream(&reference, &file.digest, &self.auth)
                .await
                .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
            verify_layer_stream(file, stream).await?;
        }
        // A later deployment still verifies its own downloaded bytes.
        Ok((manifest_bytes, bytes, inventory.files))
    }
}

/// Hash the bounded transport stream incrementally. No layer may be missing,
/// short, oversized, or different from the signed inventory.
async fn verify_layer_stream<B, E>(
    file: &NativeServerFile,
    mut stream: impl Stream<Item = Result<B, E>> + Unpin,
) -> Result<(), NativeServerPublicationError>
where
    B: AsRef<[u8]>,
{
    if file.bytes == 0
        || file.bytes > rustok_runtime::MAX_DEPLOYMENT_ARTIFACT_BYTES
        || !is_sha256_digest(&file.digest)
    {
        return Err(NativeServerPublicationError::VerificationRejected);
    }
    let mut remaining = file.bytes;
    let mut hash = Sha256::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
        let bytes = chunk.as_ref();
        remaining = remaining
            .checked_sub(bytes.len() as u64)
            .ok_or(NativeServerPublicationError::VerificationRejected)?;
        hash.update(bytes);
    }
    if remaining != 0 || format!("sha256:{}", hex::encode(hash.finalize())) != file.digest {
        return Err(NativeServerPublicationError::VerificationRejected);
    }
    Ok(())
}

#[async_trait]
impl<S: NativeServerSignatureVerifier> crate::NativeReleaseExecutableReader
    for OciNativeServerPublicationVerifier<S>
{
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
        artifact
            .validate()
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        let reference = RegistryReference::new(
            artifact.registry.clone(),
            artifact.repository.clone(),
            artifact.digest.clone(),
        )
        .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
        if !is_sha256_digest(&file.digest)
            || file.bytes == 0
            || file.bytes > rustok_runtime::MAX_DEPLOYMENT_ARTIFACT_BYTES
        {
            return Err(NativeServerPublicationError::VerificationRejected);
        }
        let stream = self
            .layers
            .pull_blob_stream(&reference, &file.digest, &self.auth)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?;
        Ok(stream
            .map(|chunk| chunk.map_err(|_| NativeServerPublicationError::VerificationUnavailable))
            .boxed())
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
            let (manifest_bytes, config_bytes, verified_files) =
                self.read_verified_artifact(&command.artifact).await?;
            Ok(NativeServerPublicationVerification {
                artifact: signature.artifact,
                signature: signature.signature,
                policy_revision: signature.policy_revision,
                signer_identity: signature.signer_identity,
                signature_verified: true,
                manifest_bytes,
                config_bytes,
                verified_files,
            })
        };
        tokio::time::timeout(VERIFICATION_TIMEOUT, operation)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?
    }
}

#[async_trait]
impl<S: NativeServerSignatureVerifier> crate::NativeReleaseEvidenceVerifier
    for OciNativeServerPublicationVerifier<S>
{
    async fn verify_evidence(
        &self,
        receipt: &crate::NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        plan: &rustok_build::BuildExecutionPlan,
        build: &crate::NativeServerBuildEvidenceReference,
        tests: &crate::NativeReleaseTestEvidenceReference,
    ) -> Result<crate::NativeReleaseEvidenceDocuments, NativeServerPublicationError> {
        if authority != &receipt.authority {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        let operation = async {
            // Recheck the original server signature AND full shipped bytes
            // under the current trust policy, rather than trusting historical
            // signature success or merely hashing the evidence manifests.
            let server = self.verify(&receipt.command, authority).await?;
            let inventory = verify_native_server_inventory(
                &receipt.command.artifact,
                &server.manifest_bytes,
                &server.config_bytes,
            )
            .map_err(|_| NativeServerPublicationError::VerificationRejected)?;
            if server.verified_files != receipt.inventory.files || inventory != receipt.inventory {
                return Err(NativeServerPublicationError::VerificationRejected);
            }
            let docs = self
                .read_release_documents(receipt, authority, build, tests)
                .await?;
            crate::validate_native_server_build_evidence(receipt, plan, &docs.build)?;
            crate::NativeReleaseTestEvidence::verify_for(&docs.tests, receipt, build, plan)?;
            Ok(docs)
        };
        tokio::time::timeout(VERIFICATION_TIMEOUT, operation)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?
    }
}

#[async_trait]
impl<S: NativeServerSignatureVerifier> crate::NativeReleaseBundleVerifier
    for OciNativeServerPublicationVerifier<S>
{
    async fn verify_bundle(
        &self,
        publication: &crate::NativeServerPublicationReceipt,
        authority: &NativeServerPublicationAuthority,
        bundle: &crate::NativeReleaseBundleReference,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        if authority != &publication.authority {
            return Err(NativeServerPublicationError::Unauthorized);
        }
        tokio::time::timeout(
            VERIFICATION_TIMEOUT,
            self.read_signed_server_referrer(
                publication,
                authority,
                &bundle.artifact,
                &bundle.signature,
                crate::NATIVE_RELEASE_BUNDLE_MEDIA_TYPE,
                crate::MAX_NATIVE_RELEASE_BUNDLE_BYTES,
            ),
        )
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
        max_bytes: u64,
    ) -> Result<Vec<u8>, NativeServerPublicationError> {
        if !(1..=max_bytes).contains(&size) {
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
                .blob(&reference, &crate::trust::sha256_digest(b"{}"), 2, 2)
                .await?;
            if empty != b"{}" {
                return Err(NativeServerPublicationError::VerificationRejected);
            }
            let bundle = self
                .blob(
                    &reference,
                    &descriptor.digest,
                    descriptor.bytes,
                    crate::MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES,
                )
                .await?;
            descriptor.verify_bundle(artifact, &bundle)?;
            Ok(bundle)
        };
        tokio::time::timeout(VERIFICATION_TIMEOUT, operation)
            .await
            .map_err(|_| NativeServerPublicationError::VerificationUnavailable)?
    }
}

#[cfg(test)]
mod layer_tests {
    use super::*;

    #[tokio::test]
    async fn native_server_layer_stream_checks_complete_exact_signed_bytes() {
        let payload = b"native-server-exact";
        let file = NativeServerFile {
            name: "rustok-server".into(),
            media_type: crate::NATIVE_SERVER_LAYER_MEDIA_TYPE.into(),
            digest: crate::trust::sha256_digest(payload),
            bytes: payload.len() as u64,
            mode: 0o755,
        };
        let file = &file;
        let check = |chunks: Vec<Result<&'static [u8], ()>>| async move {
            verify_layer_stream(file, futures_util::stream::iter(chunks)).await
        };
        check(vec![Ok(&payload[..5]), Ok(&payload[5..])])
            .await
            .unwrap();
        assert!(matches!(
            check(vec![Ok(b"native-server-wrong")]).await,
            Err(NativeServerPublicationError::VerificationRejected)
        ));
        assert!(matches!(
            check(vec![Ok(&payload[..5])]).await,
            Err(NativeServerPublicationError::VerificationRejected)
        ));
        assert!(matches!(
            check(vec![Ok(payload), Ok(b"x")]).await,
            Err(NativeServerPublicationError::VerificationRejected)
        ));
        assert!(matches!(
            check(vec![Ok(&payload[..5]), Err(())]).await,
            Err(NativeServerPublicationError::VerificationUnavailable)
        ));
        assert!(matches!(
            check(vec![]).await,
            Err(NativeServerPublicationError::VerificationRejected)
        ));
    }
}
