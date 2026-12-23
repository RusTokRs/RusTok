use async_trait::async_trait;
use rustok_api::{
    EventDeliveryConfigurationSnapshot, EventDeliveryControl, EventDeliveryControlError,
    EventDeliveryUpdateOutcome,
};
use std::{sync::Arc, time::Duration};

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
        let event_runtime = self.runtime.shared_get::<Arc<EventRuntime>>();
        let active_profile = event_runtime
            .as_ref()
            .map(|runtime| runtime.delivery_profile)
            .unwrap_or(configuration.active_profile);
        let publisher = self
            .runtime
            .shared_get::<rustok_events_module::iggy_module_delivery_worker::IggyJournalPublisherConfig>();
        let active_route_ready = match event_runtime {
            Some(runtime) => Some(
                tokio::time::timeout(
                    Duration::from_secs(2),
                    runtime.check_transport_readiness(publisher.as_ref()),
                )
                .await
                .is_ok_and(|result| result.is_ok()),
            ),
            None => None,
        };
        Ok(EventDeliveryConfigurationSnapshot {
            active_profile: active_profile.as_str().to_string(),
            desired_profile: configuration.desired_profile.as_str().to_string(),
            iggy_mode: configuration.iggy_mode,
            iggy_configured: configuration.iggy_configured,
            iggy_journal_ready: configuration.iggy_journal_ready,
            active_route_ready,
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
            .shared_get::<Arc<EventRuntime>>()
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
        let counters = self.0.tenant_counters(tenant_id).await.map_err(|error| {
            tracing::warn!(%error, "Outbox tenant diagnostics query failed");
            rustok_api::PortError::unavailable(
                "outbox_diagnostics_unavailable",
                "Outbox diagnostics are unavailable",
            )
        })?;
        Ok(rustok_api::OutboxTenantDiagnosticsSnapshot {
            pending: counters.pending,
            dispatched: counters.dispatched,
            failed: counters.failed,
            max_retry_count: counters.max_retry_count,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::settings::RustokSettings;
    use rustok_core::events::MemoryTransport;

    #[tokio::test]
    async fn core_only_events_configuration_does_not_require_connector_schema() {
        let db =
            crate::services::event_delivery_settings_service::event_delivery_settings_test_db()
                .await;
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let configuration = ServerEventDeliveryControl::new(ctx.clone())
            .configuration()
            .await
            .unwrap();
        assert_eq!(configuration.active_profile, "outbox");
        assert_eq!(configuration.iggy_mode, "inactive");
        assert!(!configuration.iggy_configured && !configuration.iggy_journal_ready);
        let result = ServerEventDeliveryControl::new(ctx)
            .update_profile("iggy".into(), Uuid::nil())
            .await;
        assert!(result.unwrap_err().to_string().contains("not installed"));
    }

    #[tokio::test]
    async fn route_status_uses_published_runtime_not_configured_profile() {
        let db = rustok_test_utils::db::setup_test_db_with_migrations::<
            rustok_migrations::SqliteTestMigrator,
        >()
        .await;
        let mut settings = RustokSettings::default();
        settings.events.delivery_profile = EventDeliveryProfile::Outbox;
        let ctx = ServerRuntimeContext::new(db, settings);
        let control = ServerEventDeliveryControl::new(ctx.clone());
        assert_eq!(
            control.configuration().await.unwrap().active_route_ready,
            None
        );

        // A runtime selecting Iggy without a valid journal binding must not
        // report the configured Outbox route as healthy.
        ctx.shared_insert(Arc::new(EventRuntime {
            delivery_profile: EventDeliveryProfile::Iggy,
            iggy_mode: None,
            iggy_consumer_runtime: None,
            transport: Arc::new(MemoryTransport::with_capacity(8)),
            listener_bus: MemoryTransport::with_capacity(8).event_bus(),
            relay_config: None,
            outbox_retention: None,
            owner_receipt_retention: None,
            channel_capacity: 8,
            relay_fallback_active: false,
        }));
        let configuration = control.configuration().await.unwrap();
        assert_eq!(configuration.active_profile, "iggy");
        assert_eq!(configuration.desired_profile, "outbox");
        assert_eq!(configuration.active_route_ready, Some(false));
    }
}
