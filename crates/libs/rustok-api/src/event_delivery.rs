use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum EventDeliveryControlError {
    #[error("invalid event delivery profile: {0}")]
    InvalidProfile(String),
    #[error("event delivery configuration failed: {0}")]
    Configuration(String),
    #[error("event delivery profile update failed: {0}")]
    UpdateFailed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventDeliveryConfigurationSnapshot {
    pub active_profile: String,
    pub desired_profile: String,
    pub iggy_mode: String,
    pub iggy_configured: bool,
    pub iggy_journal_ready: bool,
    /// Observation of the admitted route, not end-to-end delivery or consumer lag.
    /// `None` means this host has no published delivery runtime.
    pub active_route_ready: Option<bool>,
    pub restart_required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventDeliveryUpdateOutcome {
    pub desired_profile: String,
    pub restart_required: bool,
}

#[async_trait]
pub trait EventDeliveryControl: Send + Sync {
    async fn configuration(
        &self,
    ) -> Result<EventDeliveryConfigurationSnapshot, EventDeliveryControlError>;

    async fn update_profile(
        &self,
        profile: String,
        actor_id: Uuid,
    ) -> Result<EventDeliveryUpdateOutcome, EventDeliveryControlError>;
}

#[derive(Clone)]
pub struct SharedEventDeliveryControl(pub Arc<dyn EventDeliveryControl>);

impl std::fmt::Debug for SharedEventDeliveryControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedEventDeliveryControl").finish()
    }
}

/// Tenant-scoped diagnostics from the admitted Outbox backend, not a publisher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxTenantDiagnosticsSnapshot {
    pub pending: u64,
    pub dispatched: u64,
    pub failed: u64,
    pub max_retry_count: u64,
}

#[async_trait]
pub trait OutboxTenantDiagnostics: Send + Sync {
    /// The caller must authorize the tenant before reading its diagnostics.
    async fn snapshot(
        &self,
        tenant_id: Uuid,
    ) -> Result<OutboxTenantDiagnosticsSnapshot, crate::PortError>;
}

#[derive(Clone)]
pub struct SharedOutboxTenantDiagnostics(pub Arc<dyn OutboxTenantDiagnostics>);
