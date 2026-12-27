use super::*;
use crate::native_owner::server::{decode, encode};
use crate::native_owner_proto::{
    native_build_owner_service_client::NativeBuildOwnerServiceClient, *,
};
use rustok_worker_transport::MutualTlsClientConfig;
use std::time::Duration;
use tonic::{
    Request,
    transport::{Channel, Endpoint},
};

#[derive(Debug, thiserror::Error)]
pub enum NativeOwnerConnectError {
    #[error("invalid native owner TLS configuration: {0}")]
    InvalidConfiguration(String),
    #[error("native owner gRPC connection failed: {0}")]
    Transport(#[from] tonic::transport::Error),
}

/// Native worker's only owner-facing client. Clone the multiplexed gRPC
/// channel for every RPC: holding a mutex across verification would prevent
/// renewals until the long operation settled.
#[derive(Clone)]
pub struct GrpcNativeBuildOwner {
    client: NativeBuildOwnerServiceClient<Channel>,
    timeout: Duration,
}

impl GrpcNativeBuildOwner {
    pub async fn connect_with_tls(
        endpoint: Endpoint,
        tls: &MutualTlsClientConfig,
        timeout: Duration,
    ) -> Result<Self, NativeOwnerConnectError> {
        if endpoint.uri().scheme_str() != Some("https") || timeout.is_zero() {
            return Err(NativeOwnerConnectError::InvalidConfiguration(
                "native owner requires HTTPS/mTLS and a finite request timeout".into(),
            ));
        }
        tls.validate()
            .map_err(NativeOwnerConnectError::InvalidConfiguration)?;
        let channel = endpoint
            .tls_config(tls.tls_config())?
            .connect_timeout(timeout)
            .connect()
            .await?;
        Ok(Self {
            client: NativeBuildOwnerServiceClient::new(channel)
                .max_decoding_message_size(NATIVE_OWNER_MAX_MESSAGE_BYTES)
                .max_encoding_message_size(NATIVE_OWNER_MAX_MESSAGE_BYTES),
            timeout,
        })
    }

    fn request<T>(&self, value: T) -> Request<T> {
        let mut request = Request::new(value);
        request.set_timeout(self.timeout);
        request
    }

    pub async fn claim(
        &self,
        request: NativeCandidateLeaseRequest,
    ) -> Result<NativeCandidateWorkDescriptor, Status> {
        let mut client = self.client.clone();
        let work: NativeCandidateWorkDescriptor = decode(
            &client
                .claim(self.request(ClaimRequest {
                    request_json: encode(&request)?,
                }))
                .await?
                .into_inner()
                .work_json,
        )?;
        work.validate()
            .map_err(|_| Status::data_loss("invalid native owner work descriptor"))?;
        if work.lease.build_id != request.build_id || work.lease.request_id != request.request_id {
            return Err(Status::data_loss("native owner claim identity changed"));
        }
        Ok(work)
    }

    pub async fn renew(
        &self,
        request: NativeOwnerRenewRequest,
    ) -> Result<NativeCandidateLease, Status> {
        let mut client = self.client.clone();
        let lease: NativeCandidateLease = decode(
            &client
                .renew(self.request(RenewRequest {
                    request_json: encode(&request)?,
                }))
                .await?
                .into_inner()
                .lease_json,
        )?;
        if lease.build_id != request.request.build_id
            || lease.request_id != request.request.request_id
            || lease.lease_id != request.lease_id
            || lease.expires_at_ms < request.observed_expires_at_ms
            || lease.worker_id.is_nil()
            || lease.expires_at_ms <= lease.issued_at_ms
        {
            return Err(Status::data_loss("native owner renewal identity changed"));
        }
        Ok(lease)
    }

    pub async fn reserve_server(
        &self,
        intent: NativeServerPublicationIntent,
    ) -> Result<(), Status> {
        intent
            .validate()
            .map_err(|_| Status::invalid_argument("invalid native server intent"))?;
        let mut client = self.client.clone();
        let proof: NativeServerPublicationConfirmation = decode(
            &client
                .reserve_server(self.request(ReserveServerRequest {
                    intent_json: encode(&intent)?,
                }))
                .await?
                .into_inner()
                .confirmation_json,
        )?;
        proof
            .validate_for(&intent)
            .map_err(|_| Status::data_loss("native server reservation changed"))
    }
    pub async fn check_server(&self, intent: NativeServerPublicationIntent) -> Result<(), Status> {
        intent
            .validate()
            .map_err(|_| Status::invalid_argument("invalid native server intent"))?;
        let mut client = self.client.clone();
        let proof: NativeServerPublicationConfirmation = decode(
            &client
                .check_server(self.request(CheckServerRequest {
                    intent_json: encode(&intent)?,
                }))
                .await?
                .into_inner()
                .confirmation_json,
        )?;
        proof
            .validate_for(&intent)
            .map_err(|_| Status::data_loss("native server authorization changed"))
    }
    pub async fn record_server(
        &self,
        command: NativeServerPublicationCommand,
    ) -> Result<NativeServerPublicationReceipt, Status> {
        let mut client = self.client.clone();
        let receipt: NativeServerPublicationReceipt = decode(
            &client
                .record_server(self.request(RecordServerRequest {
                    command_json: encode(&command)?,
                }))
                .await?
                .into_inner()
                .receipt_json,
        )?;
        if receipt.command != command
            || receipt.inventory.validate().is_err()
            || receipt.inventory.identity.lease_id != command.lease_id
            || receipt.inventory.identity.binding.build_id != command.lease_request.build_id
            || receipt.inventory.identity.worker_id != receipt.authority.worker_id
        {
            return Err(Status::data_loss(
                "native server publication receipt changed",
            ));
        }
        Ok(receipt)
    }

    pub async fn prepare_bundle(
        &self,
        request: NativeOwnerReleaseRequest,
    ) -> Result<NativeOwnerBundleTicket, Status> {
        request.validate()?;
        let mut client = self.client.clone();
        let ticket: NativeOwnerBundleTicket = decode(
            &client
                .prepare_bundle(self.request(PrepareBundleRequest {
                    request_json: encode(&request)?,
                }))
                .await?
                .into_inner()
                .ticket_json,
        )?;
        ticket.validate_for(&request)?;
        Ok(ticket)
    }

    pub async fn recheck_bundle(&self, ticket: &NativeOwnerBundleTicket) -> Result<(), Status> {
        let request = ticket.recheck_request();
        let mut client = self.client.clone();
        let confirmation: NativeOwnerBundleConfirmation = decode(
            &client
                .recheck_bundle(self.request(RecheckBundleRequest {
                    request_json: encode(&request)?,
                }))
                .await?
                .into_inner()
                .confirmation_json,
        )?;
        if confirmation.ticket_id != request.ticket_id
            || confirmation.payload_digest != request.payload_digest
        {
            return Err(Status::data_loss(
                "native owner publication confirmation changed",
            ));
        }
        Ok(())
    }

    pub async fn admit_bundle(
        &self,
        request: NativeOwnerAdmitRequest,
    ) -> Result<NativeOwnerAdmissionReceipt, Status> {
        request.request.validate()?;
        let mut client = self.client.clone();
        let receipt: NativeOwnerAdmissionReceipt = decode(
            &client
                .admit_bundle(self.request(AdmitBundleRequest {
                    command_json: encode(&request)?,
                }))
                .await?
                .into_inner()
                .receipt_json,
        )?;
        if receipt.request != request.request
            || receipt.bundle != request.bundle
            || receipt.bundle_payload.attempt_id != request.request.attempt_id
            || receipt.bundle_payload.publication.command.publication_id
                != request.request.publication_id
            || receipt
                .bundle_payload
                .publication
                .command
                .lease_request
                .build_id
                != request.request.build_id
            || receipt.bundle_payload.build_evidence != request.request.build_evidence
            || receipt.bundle_payload.test_evidence != request.request.test_evidence
            || super::sha2_local::digest(
                &receipt
                    .bundle_payload
                    .encode()
                    .map_err(|_| Status::data_loss("invalid native admission payload"))?,
            ) != receipt.payload_digest
        {
            return Err(Status::data_loss("native owner admission receipt changed"));
        }
        Ok(receipt)
    }
}
