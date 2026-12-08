use async_trait::async_trait;
use rustok_api::{
    EventDeliveryConfigurationSnapshot, EventDeliveryControl, EventDeliveryControlError,
    EventDeliveryUpdateOutcome,
};
use uuid::Uuid;

use crate::common::settings::EventDeliveryProfile;
use crate::services::event_delivery_settings_service::EventDeliverySettingsService;
use crate::services::event_transport_factory::EventRuntime;
use crate::services::server_runtime_context::ServerRuntimeContext;

#[derive(Clone)]
pub struct ServerEventDeliveryControl {
    runtime: ServerRuntimeContext,
}

impl ServerEventDeliveryControl {
    pub fn new(runtime: ServerRuntimeContext) -> Self {
        Self { runtime }
    }
}

#[async_trait]
impl EventDeliveryControl for ServerEventDeliveryControl {
    async fn configuration(
        &self,
    ) -> Result<EventDeliveryConfigurationSnapshot, EventDeliveryControlError> {
        let configuration = EventDeliverySettingsService::configuration(&self.runtime)
            .await
            .map_err(|error| EventDeliveryControlError::Configuration(error.to_string()))?;
        let active_profile = self
            .runtime
            .shared_get::<std::sync::Arc<EventRuntime>>()
            .map(|runtime| runtime.delivery_profile)
            .unwrap_or(configuration.active_profile);
        let iggy = crate::services::iggy_connector_settings_service::IggyConnectorSettingsService::configuration(&self.runtime)
            .await
            .map_err(|error| EventDeliveryControlError::Configuration(error.to_string()))?;

        Ok(EventDeliveryConfigurationSnapshot {
            active_profile: active_profile.as_str().to_string(),
            desired_profile: configuration.desired_profile.as_str().to_string(),
            iggy_mode: iggy.desired_mode,
            iggy_configured: configuration.iggy_configured,
            iggy_journal_ready: configuration.iggy_journal_ready,
            restart_required: active_profile != configuration.desired_profile,
        })
    }

    async fn update_profile(
        &self,
        profile: String,
        actor_id: Uuid,
    ) -> Result<EventDeliveryUpdateOutcome, EventDeliveryControlError> {
        let profile = EventDeliveryProfile::parse(&profile).ok_or_else(|| {
            EventDeliveryControlError::InvalidProfile(
                "profile must be one of: outbox, iggy".to_string(),
            )
        })?;
        EventDeliverySettingsService::save_profile(&self.runtime, profile, actor_id)
            .await
            .map_err(|error| EventDeliveryControlError::UpdateFailed(error.to_string()))?;
        let active_profile = self
            .runtime
            .shared_get::<std::sync::Arc<EventRuntime>>()
            .map(|runtime| runtime.delivery_profile)
            .unwrap_or(self.runtime.settings().events.delivery_profile);

        Ok(EventDeliveryUpdateOutcome {
            desired_profile: profile.as_str().to_string(),
            restart_required: active_profile != profile,
        })
    }
}

/// Binds the admin read port to the Outbox observer admitted by Events.
pub(super) struct ServerOutboxTenantDiagnostics(pub rustok_events_module::OutboxQueueObserver);

#[async_trait]
impl rustok_api::OutboxTenantDiagnostics for ServerOutboxTenantDiagnostics {
    async fn snapshot(
        &self,
        tenant_id: Uuid,
    ) -> Result<rustok_api::OutboxTenantDiagnosticsSnapshot, rustok_api::PortError> {
        use rustok_core::{HealthStatus, RusToKModule};

        let counters = self.0.tenant_counters(tenant_id).await.map_err(|error| {
            tracing::warn!(%error, "Outbox tenant diagnostics query failed");
            rustok_api::PortError::unavailable(
                "outbox_diagnostics_unavailable",
                "Outbox diagnostics are unavailable",
            )
        })?;
        let health = match rustok_outbox::OutboxModule.health().await {
            HealthStatus::Healthy => "healthy",
            HealthStatus::Degraded => "degraded",
            HealthStatus::Unhealthy => "unhealthy",
        };
        Ok(rustok_api::OutboxTenantDiagnosticsSnapshot {
            health,
            pending: counters.pending,
            dispatched: counters.dispatched,
            failed: counters.failed,
            max_retry_count: counters.max_retry_count,
        })
    }
}
