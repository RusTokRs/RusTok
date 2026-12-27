use super::*;
use crate::native_owner_proto::{
    native_build_owner_service_server::{NativeBuildOwnerService, NativeBuildOwnerServiceServer},
    *,
};
use rustok_worker_transport::{WorkerAdmission, peer_certificate_fingerprint};
use std::sync::Arc;
use tonic::{Request, Response};

/// Separate native owner listener; promoted-build execution endpoints do not
/// route here. Reserve an independent bounded renewal lane so a long owner
/// verification cannot starve the same worker's heartbeat.
pub struct NativeBuildOwnerGrpcService<P> {
    port: Arc<P>,
    operations: WorkerAdmission,
    renewals: WorkerAdmission,
}

impl<P: NativeBuildOwnerPort> NativeBuildOwnerGrpcService<P> {
    pub fn new(port: Arc<P>, operations: WorkerAdmission, renewals: WorkerAdmission) -> Self {
        Self {
            port,
            operations,
            renewals,
        }
    }

    pub fn into_tonic_service(self) -> NativeBuildOwnerServiceServer<Self> {
        NativeBuildOwnerServiceServer::new(self)
            .max_decoding_message_size(NATIVE_OWNER_MAX_MESSAGE_BYTES)
            .max_encoding_message_size(NATIVE_OWNER_MAX_MESSAGE_BYTES)
    }
}

pub(super) fn decode<'de, T: Deserialize<'de>>(bytes: &'de [u8]) -> Result<T, Status> {
    if bytes.is_empty() || bytes.len() > NATIVE_OWNER_MAX_MESSAGE_BYTES - 1024 {
        return Err(Status::resource_exhausted(
            "native owner message outside bound",
        ));
    }
    serde_json::from_slice(bytes).map_err(|_| Status::invalid_argument("invalid native owner DTO"))
}

pub(super) fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, Status> {
    let bytes = serde_json::to_vec(value)
        .map_err(|_| Status::internal("native owner DTO encoding failed"))?;
    if bytes.is_empty() || bytes.len() > NATIVE_OWNER_MAX_MESSAGE_BYTES - 1024 {
        return Err(Status::resource_exhausted(
            "native owner message outside bound",
        ));
    }
    Ok(bytes)
}

#[tonic::async_trait]
impl<P: NativeBuildOwnerPort> NativeBuildOwnerService for NativeBuildOwnerGrpcService<P> {
    async fn claim(
        &self,
        request: Request<ClaimRequest>,
    ) -> Result<Response<ClaimResponse>, Status> {
        let peer = peer_certificate_fingerprint(&request)?;
        let command: NativeCandidateLeaseRequest = decode(&request.into_inner().request_json)?;
        let _permit = self.operations.acquire().await?;
        let work = self.port.claim(&peer, command).await?;
        Ok(Response::new(ClaimResponse {
            work_json: encode(&work)?,
        }))
    }

    async fn renew(
        &self,
        request: Request<RenewRequest>,
    ) -> Result<Response<RenewResponse>, Status> {
        let peer = peer_certificate_fingerprint(&request)?;
        let command = decode(&request.into_inner().request_json)?;
        let _permit = self.renewals.acquire().await?;
        let lease = self.port.renew(&peer, command).await?;
        Ok(Response::new(RenewResponse {
            lease_json: encode(&lease)?,
        }))
    }

    async fn reserve_server(
        &self,
        request: Request<ReserveServerRequest>,
    ) -> Result<Response<ServerIntentConfirmation>, Status> {
        let peer = peer_certificate_fingerprint(&request)?;
        let intent: NativeServerPublicationIntent = decode(&request.into_inner().intent_json)?;
        intent
            .validate()
            .map_err(|_| Status::invalid_argument("invalid native server intent"))?;
        let _permit = self.operations.acquire().await?;
        let proof = self.port.reserve_server(&peer, intent).await?;
        Ok(Response::new(ServerIntentConfirmation {
            confirmation_json: encode(&proof)?,
        }))
    }
    async fn check_server(
        &self,
        request: Request<CheckServerRequest>,
    ) -> Result<Response<ServerIntentConfirmation>, Status> {
        let peer = peer_certificate_fingerprint(&request)?;
        let intent: NativeServerPublicationIntent = decode(&request.into_inner().intent_json)?;
        intent
            .validate()
            .map_err(|_| Status::invalid_argument("invalid native server intent"))?;
        let _permit = self.operations.acquire().await?;
        let proof = self.port.check_server(&peer, intent).await?;
        Ok(Response::new(ServerIntentConfirmation {
            confirmation_json: encode(&proof)?,
        }))
    }
    async fn record_server(
        &self,
        request: Request<RecordServerRequest>,
    ) -> Result<Response<RecordServerResponse>, Status> {
        let peer = peer_certificate_fingerprint(&request)?;
        let command = decode(&request.into_inner().command_json)?;
        let _permit = self.operations.acquire().await?;
        let receipt = self.port.record_server(&peer, command).await?;
        Ok(Response::new(RecordServerResponse {
            receipt_json: encode(&receipt)?,
        }))
    }

    async fn prepare_bundle(
        &self,
        request: Request<PrepareBundleRequest>,
    ) -> Result<Response<PrepareBundleResponse>, Status> {
        let peer = peer_certificate_fingerprint(&request)?;
        let command: NativeOwnerReleaseRequest = decode(&request.into_inner().request_json)?;
        command.validate()?;
        let _permit = self.operations.acquire().await?;
        let ticket = self.port.prepare_bundle(&peer, command).await?;
        Ok(Response::new(PrepareBundleResponse {
            ticket_json: encode(&ticket)?,
        }))
    }

    async fn recheck_bundle(
        &self,
        request: Request<RecheckBundleRequest>,
    ) -> Result<Response<RecheckBundleResponse>, Status> {
        let peer = peer_certificate_fingerprint(&request)?;
        let command: NativeOwnerBundleRecheck = decode(&request.into_inner().request_json)?;
        command.request.validate()?;
        let _permit = self.operations.acquire().await?;
        let proof = self.port.recheck_bundle(&peer, command).await?;
        Ok(Response::new(RecheckBundleResponse {
            confirmation_json: encode(&proof)?,
        }))
    }

    async fn admit_bundle(
        &self,
        request: Request<AdmitBundleRequest>,
    ) -> Result<Response<AdmitBundleResponse>, Status> {
        let peer = peer_certificate_fingerprint(&request)?;
        let command: NativeOwnerAdmitRequest = decode(&request.into_inner().command_json)?;
        command.request.validate()?;
        let _permit = self.operations.acquire().await?;
        let receipt = self.port.admit_bundle(&peer, command).await?;
        Ok(Response::new(AdmitBundleResponse {
            receipt_json: encode(&receipt)?,
        }))
    }
}
