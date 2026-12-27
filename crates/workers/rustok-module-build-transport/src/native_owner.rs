//! Native owner/worker transport. Current typed DTOs only, no promoted build
//! fallback, platform actor DTO, database configuration or sealed owner permit.
use async_trait::async_trait;
use rustok_modules::{
    NativeCandidateLease, NativeCandidateLeaseRequest, NativeCandidateWorkDescriptor,
    NativeReleaseBundleReference, NativeReleaseTestEvidenceReference,
    NativeServerBuildEvidenceReference, NativeServerPublicationCommand,
    NativeServerPublicationConfirmation, NativeServerPublicationIntent,
    NativeServerPublicationReceipt,
};
use rustok_worker_transport::PeerCertificateFingerprint;
use serde::{Deserialize, Serialize};
use tonic::Status;
use uuid::Uuid;

mod client;
#[cfg(feature = "native-owner-host")]
mod host;
mod server;
pub use client::{GrpcNativeBuildOwner, NativeOwnerConnectError};
#[cfg(feature = "native-owner-host")]
pub use host::{
    NativeBuildOwnerHost, NativeOwnerPeerResolver, NativeOwnerPeerScope,
    RegistryNativeOwnerResolver,
};
#[cfg(feature = "native-owner-host")]
pub mod launcher;
pub use server::NativeBuildOwnerGrpcService;

/// Separate unary framing bound; source manifest is at most two MiB but
/// JSON escaping may expand it. No CAS archive or artifact body is carried.
pub const NATIVE_OWNER_MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerRenewRequest {
    pub request: NativeCandidateLeaseRequest,
    pub lease_id: Uuid,
    pub observed_expires_at_ms: i64,
}

/// Host-resolved release assignment identity and immutable artifact refs.
/// The peer cannot submit an actor, role selection, policy or evidence verdict.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerReleaseRequest {
    pub attempt_id: Uuid,
    pub build_id: Uuid,
    pub publication_id: Uuid,
    pub release_request_id: Uuid,
    pub build_evidence: NativeServerBuildEvidenceReference,
    pub test_evidence: NativeReleaseTestEvidenceReference,
}

impl NativeOwnerReleaseRequest {
    pub fn validate(&self) -> Result<(), Status> {
        if self.attempt_id.is_nil()
            || self.build_id.is_nil()
            || self.publication_id.is_nil()
            || self.release_request_id.is_nil()
        {
            return Err(Status::invalid_argument(
                "invalid native release assignment identity",
            ));
        }
        for reference in [
            &self.build_evidence.artifact,
            &self.build_evidence.signature,
            &self.test_evidence.artifact,
            &self.test_evidence.signature,
        ] {
            reference
                .validate()
                .map_err(|_| Status::invalid_argument("invalid evidence reference"))?;
        }
        Ok(())
    }
}

/// Non-authoritative wire output of the host; only the host retains the
/// sealed permit. Workers must check the content and request binding and
/// recheck this ticket before every external operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerBundleTicket {
    pub ticket_id: Uuid,
    pub request: NativeOwnerReleaseRequest,
    pub lease_id: Uuid,
    pub worker_id: Uuid,
    pub payload: rustok_modules::NativeReleaseBundlePayload,
    pub payload_digest: String,
}

impl NativeOwnerBundleTicket {
    pub fn validate_for(&self, request: &NativeOwnerReleaseRequest) -> Result<(), Status> {
        use sha2_local::digest;
        if self.ticket_id.is_nil()
            || self.lease_id.is_nil()
            || self.worker_id.is_nil()
            || &self.request != request
            || self.payload.attempt_id != request.attempt_id
            || self.payload.publication.command.publication_id != request.publication_id
            || self.payload.publication.command.lease_request.build_id != request.build_id
            || self.payload.publication.command.lease_id != self.lease_id
            || self.payload.publication.authority.worker_id != self.worker_id
            || self.payload.build_evidence != request.build_evidence
            || self.payload.test_evidence != request.test_evidence
            || digest(
                &self
                    .payload
                    .encode()
                    .map_err(|_| Status::data_loss("invalid native payload"))?,
            ) != self.payload_digest
        {
            return Err(Status::data_loss(
                "native bundle ticket identity or payload changed",
            ));
        }
        Ok(())
    }

    pub fn recheck_request(&self) -> NativeOwnerBundleRecheck {
        NativeOwnerBundleRecheck {
            ticket_id: self.ticket_id,
            request: self.request.clone(),
            payload_digest: self.payload_digest.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerBundleRecheck {
    pub ticket_id: Uuid,
    pub request: NativeOwnerReleaseRequest,
    pub payload_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerBundleConfirmation {
    pub ticket_id: Uuid,
    pub payload_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerAdmitRequest {
    pub request: NativeOwnerReleaseRequest,
    pub bundle: NativeReleaseBundleReference,
}

/// Worker-facing acknowledgement of the exact admitted artifact. The owner
/// keeps the full audit receipt (including platform actor/context) private.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeOwnerAdmissionReceipt {
    pub request: NativeOwnerReleaseRequest,
    pub bundle: NativeReleaseBundleReference,
    pub bundle_payload: rustok_modules::NativeReleaseBundlePayload,
    pub payload_digest: String,
}

/// Domain port owned by the host. The transport passes only a fingerprint
/// obtained from actual mutually authenticated TLS and typed request DTOs.
#[async_trait]
pub trait NativeBuildOwnerPort: Send + Sync + 'static {
    async fn claim(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeCandidateLeaseRequest,
    ) -> Result<NativeCandidateWorkDescriptor, Status>;
    async fn renew(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerRenewRequest,
    ) -> Result<NativeCandidateLease, Status>;
    async fn reserve_server(
        &self,
        peer: &PeerCertificateFingerprint,
        intent: NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationConfirmation, Status>;
    async fn check_server(
        &self,
        peer: &PeerCertificateFingerprint,
        intent: NativeServerPublicationIntent,
    ) -> Result<NativeServerPublicationConfirmation, Status>;
    async fn record_server(
        &self,
        peer: &PeerCertificateFingerprint,
        command: NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationReceipt, Status>;
    async fn prepare_bundle(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerReleaseRequest,
    ) -> Result<NativeOwnerBundleTicket, Status>;
    async fn recheck_bundle(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerBundleRecheck,
    ) -> Result<NativeOwnerBundleConfirmation, Status>;
    async fn admit_bundle(
        &self,
        peer: &PeerCertificateFingerprint,
        request: NativeOwnerAdmitRequest,
    ) -> Result<NativeOwnerAdmissionReceipt, Status>;
}

mod sha2_local {
    use sha2::{Digest, Sha256};
    pub(super) fn digest(bytes: &[u8]) -> String {
        format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
    }
}

#[cfg(test)]
mod tests;
