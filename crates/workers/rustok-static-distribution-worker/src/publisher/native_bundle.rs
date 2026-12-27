//! Publication of exactly one owner-qualified complete role manifest, as a
//! fourth immutable OCI referrer and its exact keyed signature. The worker
//! never accepts a submitted raw payload or chooses the deployment roles.
use super::*;
use async_trait::async_trait;
use rustok_module_build_transport::native_owner::{GrpcNativeBuildOwner, NativeOwnerBundleTicket};
use rustok_modules::{
    MAX_NATIVE_RELEASE_BUNDLE_BYTES, MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES,
    NATIVE_RELEASE_BUNDLE_MEDIA_TYPE, NATIVE_SERVER_SIGNATURE_MEDIA_TYPE,
    NativeReleaseBundlePublication, NativeReleaseBundlePublicationAuthorizer,
    NativeReleaseBundleReference, NativeReleaseEvidenceVerifier, NativeReleaseQualificationService,
    NativeReleaseTestEvidenceReference, NativeServerBuildEvidenceReference,
    NativeServerPublicationReceipt,
};

pub(crate) async fn publish_qualified_native_bundle<A, V>(
    permit: &NativeReleaseBundlePublication,
    owner: &NativeReleaseQualificationService<A, V>,
    publisher_config_path: &Path,
) -> Result<NativeReleaseBundleReference, StaticDistributionPublisherError>
where
    A: NativeReleaseBundlePublicationAuthorizer,
    V: NativeReleaseEvidenceVerifier,
{
    let qualification = permit.qualification();
    let command = qualification.command();
    let fence = LocalFence { owner, permit };
    publish_canonical_bundle(
        &fence,
        qualification.publication(),
        &command.build_evidence,
        &command.test_evidence,
        permit.payload().encode()?,
        publisher_config_path,
    )
    .await
}

/// A remote ticket never becomes a local sealed permit. Before any external
/// stage, return its exact handle, assignment and payload digest to the owner.
pub(crate) async fn publish_remote_native_bundle(
    ticket: &NativeOwnerBundleTicket,
    owner: &GrpcNativeBuildOwner,
    publisher_config_path: &Path,
) -> Result<NativeReleaseBundleReference, StaticDistributionPublisherError> {
    ticket.validate_for(&ticket.request)?;
    let fence = RemoteFence { owner, ticket };
    publish_canonical_bundle(
        &fence,
        &ticket.payload.publication,
        &ticket.request.build_evidence,
        &ticket.request.test_evidence,
        ticket.payload.encode()?,
        publisher_config_path,
    )
    .await
}

#[async_trait]
trait BundlePublicationFence: Sync {
    async fn ensure(&self) -> Result<(), StaticDistributionPublisherError>;
}

struct LocalFence<'a, A, V> {
    owner: &'a NativeReleaseQualificationService<A, V>,
    permit: &'a NativeReleaseBundlePublication,
}
#[async_trait]
impl<A: NativeReleaseBundlePublicationAuthorizer, V: NativeReleaseEvidenceVerifier>
    BundlePublicationFence for LocalFence<'_, A, V>
{
    async fn ensure(&self) -> Result<(), StaticDistributionPublisherError> {
        self.owner
            .ensure_bundle_publication_current(self.permit)
            .await?;
        Ok(())
    }
}

struct RemoteFence<'a> {
    owner: &'a GrpcNativeBuildOwner,
    ticket: &'a NativeOwnerBundleTicket,
}
#[async_trait]
impl BundlePublicationFence for RemoteFence<'_> {
    async fn ensure(&self) -> Result<(), StaticDistributionPublisherError> {
        self.owner.recheck_bundle(self.ticket).await?;
        Ok(())
    }
}

async fn publish_canonical_bundle(
    fence: &impl BundlePublicationFence,
    receipt: &NativeServerPublicationReceipt,
    build: &NativeServerBuildEvidenceReference,
    tests: &NativeReleaseTestEvidenceReference,
    bytes: Vec<u8>,
    publisher_config_path: &Path,
) -> Result<NativeReleaseBundleReference, StaticDistributionPublisherError> {
    let config_path = publisher_config_path.to_owned();
    let config_digest = receipt.authority.publisher_config_digest.clone();
    let config = tokio::task::spawn_blocking(move || {
        StaticDistributionPublisherConfig::load(&config_path, &config_digest)
    })
    .await
    .map_err(|_| {
        StaticDistributionPublisherError::Publication(
            "bundle publisher configuration did not settle".into(),
        )
    })??;
    config.validate_native_signing_mode()?;
    let target = config.publication_target();
    let server = &receipt.command.artifact;
    if target.registry != server.registry
        || target.repository != server.repository
        || receipt.authority.registry != server.registry
        || receipt.authority.repository != server.repository
    {
        return Err(StaticDistributionPublisherError::InvalidConfig(
            "native bundle publisher target differs from verified server".into(),
        ));
    }
    if bytes.len() as u64
        > config
            .max_evidence_bytes
            .min(MAX_NATIVE_RELEASE_BUNDLE_BYTES)
    {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "qualified native release manifest exceeds publisher bound".into(),
        ));
    }
    let deadline = publication_deadline(config.publication_timeout())?;
    let operation = async {
        // No external credential broker or KMS operation before the current
        // owner has verified the independent publication grant and live lease.
        fence.ensure().await?;
        let (publisher, signer, credentials) =
            setup_publisher_and_signer(&config, &target, deadline).await?;
        let io = QualifiedBundleIo {
            fence,
            publisher: &publisher,
            signer: &signer,
            target: &target,
            credentials: &credentials,
            deadline,
            max_bytes: config.max_evidence_bytes,
        };
        publish_bundle_referrers(&io, receipt, build, tests, bytes).await
    };
    timeout_at(deadline, operation).await.map_err(|_| {
        StaticDistributionPublisherError::Publication(
            "native release bundle publication exceeded its deadline".into(),
        )
    })?
}

#[async_trait]
trait BundleIo: Sync {
    async fn fence(&self) -> Result<(), StaticDistributionPublisherError>;
    async fn publish(
        &self,
        subject: &OciArtifactReference,
        media_type: &str,
        bytes: Vec<u8>,
    ) -> Result<OciArtifactReference, StaticDistributionPublisherError>;
    async fn sign(
        &self,
        artifact: &OciArtifactReference,
    ) -> Result<Vec<u8>, StaticDistributionPublisherError>;
}

struct QualifiedBundleIo<'a, F> {
    fence: &'a F,
    publisher: &'a OciDistributionArtifactPublisher,
    signer: &'a CosignArtifactSigner,
    target: &'a OciArtifactPublicationTarget,
    credentials: &'a RegistryCredentialLease,
    deadline: Instant,
    max_bytes: u64,
}

#[async_trait]
impl<F: BundlePublicationFence> BundleIo for QualifiedBundleIo<'_, F> {
    async fn fence(&self) -> Result<(), StaticDistributionPublisherError> {
        self.fence.ensure().await?;
        PublicationAuthority {
            credentials: self.credentials,
            deadline: self.deadline,
        }
        .ensure()
    }

    async fn publish(
        &self,
        subject: &OciArtifactReference,
        media_type: &str,
        bytes: Vec<u8>,
    ) -> Result<OciArtifactReference, StaticDistributionPublisherError> {
        let max = if media_type == NATIVE_RELEASE_BUNDLE_MEDIA_TYPE {
            MAX_NATIVE_RELEASE_BUNDLE_BYTES
        } else {
            MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES
        };
        self.publisher
            .publish_build_referrer(
                self.target,
                subject,
                publication_blob(media_type, bytes),
                self.max_bytes.min(max),
            )
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))
    }

    async fn sign(
        &self,
        artifact: &OciArtifactReference,
    ) -> Result<Vec<u8>, StaticDistributionPublisherError> {
        self.signer
            .sign_native_server_bundle_until(artifact, self.credentials, self.deadline)
            .await
            .map_err(|error| StaticDistributionPublisherError::Publication(error.to_string()))
    }
}

/// The concrete adapter fences after credential acquisition, before every
/// registry/KMS stage and before returning coordinates. Do not sign a server
/// or prior evidence reference substituted for the newly created manifest.
async fn publish_bundle_referrers(
    io: &impl BundleIo,
    receipt: &NativeServerPublicationReceipt,
    build: &NativeServerBuildEvidenceReference,
    tests: &NativeReleaseTestEvidenceReference,
    bytes: Vec<u8>,
) -> Result<NativeReleaseBundleReference, StaticDistributionPublisherError> {
    tests.validate_for(&receipt.command.artifact, &receipt.command.signature, build)?;
    io.fence().await?;
    let artifact = io
        .publish(
            &receipt.command.artifact,
            NATIVE_RELEASE_BUNDLE_MEDIA_TYPE,
            bytes,
        )
        .await?;
    let server = &receipt.command.artifact;
    if artifact.validate().is_err()
        || artifact.registry != server.registry
        || artifact.repository != server.repository
        || [
            &receipt.command.artifact,
            &receipt.command.signature,
            &build.artifact,
            &build.signature,
            &tests.artifact,
            &tests.signature,
        ]
        .iter()
        .any(|reference| reference.digest == artifact.digest)
    {
        return Err(StaticDistributionPublisherError::InvalidInput(
            "native bundle artifact aliases a previous subject".into(),
        ));
    }
    io.fence().await?;
    let signature_bytes = io.sign(&artifact).await?;
    io.fence().await?;
    let signature = io
        .publish(
            &artifact,
            NATIVE_SERVER_SIGNATURE_MEDIA_TYPE,
            signature_bytes,
        )
        .await?;
    let bundle = NativeReleaseBundleReference {
        artifact,
        signature,
    };
    bundle.validate_evidence_for(receipt, build, tests)?;
    io.fence().await?;
    Ok(bundle)
}

#[cfg(test)]
mod tests;
