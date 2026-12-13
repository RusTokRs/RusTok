//! Owner-issued native lease budget shared by preparation and serving observations.

use std::{future::Future, time::Duration};

use chrono::{DateTime, Utc};
use rustok_artifact_node_transport::{
    ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE, NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION,
    proto::{
        HeartbeatAssignmentRequest,
        native_distribution_agent_service_client::NativeDistributionAgentServiceClient,
    },
};
use rustok_modules::{
    ModuleStaticDistributionAssignmentHeartbeatReceipt, ModuleStaticDistributionAssignmentWorkItem,
};
use tokio::time::{Instant, timeout_at};
use tonic::transport::{Channel, ClientTlsConfig, Endpoint};
use uuid::Uuid;

pub(crate) const RPC_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const LEASE_MARGIN: Duration = Duration::from_secs(1);
pub(crate) const REVISION: u32 = NATIVE_DISTRIBUTION_AGENT_PROTOCOL_REVISION;

pub(crate) type NativeClient = NativeDistributionAgentServiceClient<Channel>;

pub(crate) async fn connect(
    endpoint: Endpoint,
    tls: ClientTlsConfig,
) -> Result<NativeClient, String> {
    if endpoint.uri().scheme_str() != Some("https") {
        return Err("native controller requires HTTPS".into());
    }
    let channel = endpoint
        .timeout(RPC_TIMEOUT)
        .connect_timeout(RPC_TIMEOUT)
        .tls_config(tls)
        .map_err(|_| "invalid native controller TLS configuration".to_string())?
        .connect()
        .await
        .map_err(|_| "native controller connection failed".to_string())?;
    Ok(NativeClient::new(channel)
        .max_decoding_message_size(ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE)
        .max_encoding_message_size(ARTIFACT_NODE_AGENT_MAX_MESSAGE_SIZE))
}

pub(crate) struct NativeAssignmentLease {
    claim_id: Uuid,
    lease_expires_at: DateTime<Utc>,
    pub(crate) deadline: Option<Instant>,
}

impl NativeAssignmentLease {
    pub(crate) fn new(work: &ModuleStaticDistributionAssignmentWorkItem) -> Self {
        Self {
            claim_id: work.claim_id,
            lease_expires_at: work.lease_expires_at,
            deadline: None,
        }
    }

    pub(crate) fn accept(
        &mut self,
        sent_at: Instant,
        received_at: Instant,
        receipt: ModuleStaticDistributionAssignmentHeartbeatReceipt,
    ) -> Result<(), String> {
        if receipt.claim_id != self.claim_id
            || receipt.lease_expires_at < self.lease_expires_at
            || self
                .deadline
                .is_some_and(|deadline| deadline <= received_at)
        {
            return Err("native heartbeat did not renew the live assignment lease".into());
        }
        // Start at the send instant, not receipt arrival. This subtracts the
        // entire RPC delay and does not trust the node's wall clock.
        let deadline = receipt
            .remaining_window()
            .and_then(|window| window.checked_sub(LEASE_MARGIN))
            .and_then(|window| sent_at.checked_add(window))
            .filter(|deadline| *deadline > received_at)
            .ok_or_else(|| "native heartbeat left no usable lease time".to_string())?;
        self.lease_expires_at = receipt.lease_expires_at;
        self.deadline = Some(deadline);
        Ok(())
    }

    pub(crate) async fn watch<T>(
        &mut self,
        client: &mut NativeClient,
        observation: impl Future<Output = T>,
    ) -> Result<T, String> {
        tokio::pin!(observation);
        loop {
            let deadline = self.deadline.ok_or("native lease was not renewed")?;
            let now = Instant::now();
            if now >= deadline {
                return Err("native observation lease expired".into());
            }
            let next = now + HEARTBEAT_INTERVAL.min((deadline - now) / 2);
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(next) => self.renew(client).await?,
                result = &mut observation => {
                    if Instant::now() >= deadline {
                        return Err("native observation lease expired".into());
                    }
                    return Ok(result);
                },
            }
        }
    }

    pub(crate) async fn renew(&mut self, client: &mut NativeClient) -> Result<(), String> {
        let sent_at = Instant::now();
        let deadline = (sent_at + RPC_TIMEOUT).min(self.deadline.unwrap_or(sent_at + RPC_TIMEOUT));
        if sent_at >= deadline {
            return Err("native observation lease expired".into());
        }
        let response = timeout_at(
            deadline,
            client.heartbeat_assignment(HeartbeatAssignmentRequest {
                protocol_revision: REVISION,
                claim_id: self.claim_id.to_string(),
            }),
        )
        .await
        .map_err(|_| "native heartbeat exceeded the lease deadline".to_string())?
        .map_err(rpc_error)?
        .into_inner();
        validate_protocol(response.protocol_revision)?;
        let receipt: ModuleStaticDistributionAssignmentHeartbeatReceipt =
            serde_json::from_slice(&response.receipt_json)
                .map_err(|_| "invalid native heartbeat receipt".to_string())?;
        self.accept(sent_at, Instant::now(), receipt)
    }
}

pub(crate) fn validate_protocol(revision: u32) -> Result<(), String> {
    if revision != REVISION {
        return Err("native controller protocol revision does not match".into());
    }
    Ok(())
}

pub(crate) fn rpc_error(error: tonic::Status) -> String {
    format!("native controller rejected the RPC ({})", error.code())
}
