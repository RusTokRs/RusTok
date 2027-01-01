//! Host authority adapter for the Events-owned connector configuration.
use rustok_events_module::IggyConfig;
pub use rustok_events_module::IggyConnectorSettingsError;
use rustok_events_module::{
    IggyConnectorSettingsContext, IggyConnectorSettingsService as EventsSettings,
};
use rustok_iggy_connector_ports::{
    IggyConnectorConfigurationSnapshot, IggyConnectorSettingsInput, SharedIggyConnectorSettingsPort,
};
use rustok_secrets::SecretResolverRegistry;
use std::sync::Arc;
use uuid::Uuid;

use crate::services::event_transport_factory::EventRuntime;
use crate::services::server_runtime_context::ServerRuntimeContext;

pub struct IggyConnectorSettingsService;

/// Compose the actual native owner only for the validated installation.
pub fn select_connector_settings(ctx: &ServerRuntimeContext) {
    type Selected = SharedIggyConnectorSettingsPort<IggyConfig>;
    if crate::services::event_transport_factory::event_module_selection(ctx)
        .contains("iggy_connector")
    {
        let native = Arc::new(
            rustok_iggy_connector::settings_store::NativeIggyConnectorSettings::new(ctx.db_clone()),
        );
        let selected: Selected = Arc::new(rustok_iggy::config::IggySettingsAdapter::new(native));
        ctx.shared_insert(selected);
    } else {
        ctx.shared_remove::<Selected>();
    }
}

pub(crate) fn context(ctx: &ServerRuntimeContext) -> IggyConnectorSettingsContext<'_> {
    IggyConnectorSettingsContext {
        db: ctx.db(),
        deployment: &ctx.settings().events.iggy,
        selection: crate::services::event_transport_factory::event_module_selection(ctx),
        active_runtime: ctx.shared_get::<Arc<EventRuntime>>(),
        secrets: ctx.shared_get::<SecretResolverRegistry>(),
        settings_provider: ctx.shared_get::<SharedIggyConnectorSettingsPort<IggyConfig>>(),
    }
}

impl IggyConnectorSettingsService {
    pub async fn configuration(
        ctx: &ServerRuntimeContext,
    ) -> Result<IggyConnectorConfigurationSnapshot, IggyConnectorSettingsError> {
        EventsSettings::configuration(&context(ctx)).await
    }

    pub async fn save(
        ctx: &ServerRuntimeContext,
        input: IggyConnectorSettingsInput,
        actor_id: Uuid,
        actor_tenant_id: Uuid,
    ) -> Result<(), IggyConnectorSettingsError> {
        EventsSettings::save(&context(ctx), input, actor_id, actor_tenant_id).await
    }

    pub async fn resolved_config(
        ctx: &ServerRuntimeContext,
    ) -> Result<IggyConfig, IggyConnectorSettingsError> {
        EventsSettings::resolved_config(&context(ctx)).await
    }

    pub async fn readiness_error(ctx: &ServerRuntimeContext) -> Option<String> {
        EventsSettings::readiness_error(&context(ctx)).await
    }
}
