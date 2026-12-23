//! Host adapter for broker-backed Events routes. No broker setup belongs to local Outbox.

use std::{sync::Arc, time::Duration};

use rustok_cache::CacheService;
use rustok_core::events::{EventBus, EventTransport, MemoryTransport, TransactionalEventBus};
use rustok_events_module::{
    IggyConsumerRuntime, IggyJournalReplicationConfig, IggyTransportHandle, IggyTransportOpenError,
};
use rustok_modules::{
    ArtifactEventDeliveryConfig, ControlPlaneInfrastructure, ModuleControlPlane,
    SeaOrmArtifactEventSubscriptionProjector,
};

use super::{
    Error, EventDeliveryProfile, EventRuntime, EventStartupRegistration,
    OutboxRetentionRuntimeConfig, RelayConfig, RelayRuntimeConfig, Result, ServerRuntimeContext,
    ServerRuntimeContextLink, StopHandle, await_worker_startup_or_stop,
    event_runtime_shutdown_error, record_startup_cleanup_failure, settle_startup_cleanup,
    with_delivery_effects,
};
use crate::common::settings::IggyJournalSettings;
use crate::services::iggy_module_delivery_worker::{
    IggyJournalPublisherConfig, IggyModuleDeliveryConfig,
};

struct IggyStartup {
    broker: Arc<IggyTransportHandle>,
    module_delivery: IggyModuleDeliveryConfig,
    journal_publisher: Option<IggyJournalPublisherConfig>,
}

#[async_trait::async_trait]
impl EventStartupRegistration for IggyStartup {
    fn publish(self: Box<Self>, ctx: &ServerRuntimeContext) {
        ctx.shared_insert(self.module_delivery);
        if let Some(config) = self.journal_publisher {
            ctx.shared_insert(config);
        }
    }

    async fn abort(&self) -> rustok_core::Result<()> {
        rustok_events_module::close_iggy_transport(&self.broker).await
    }
}

fn iggy_start_error(error: impl std::fmt::Display) -> Error {
    Error::BadRequest(format!("Iggy event runtime admission failed: {error}"))
}

fn iggy_journal_replication(
    settings: &IggyJournalSettings,
) -> Result<IggyJournalReplicationConfig> {
    rustok_events_module::iggy_journal_replication(settings).map_err(iggy_start_error)
}

async fn open_configured_iggy(
    ctx: &ServerRuntimeContext,
    stop: &StopHandle,
) -> Result<Arc<IggyTransportHandle>> {
    let config = await_worker_startup_or_stop(
        stop,
        crate::services::iggy_connector_settings_service::IggyConnectorSettingsService::resolved_config(ctx),
    )
    .await
    .ok_or_else(event_runtime_shutdown_error)?
    .map_err(iggy_start_error)?;
    // Events owns connector creation and close. The host keeps cleanup
    // evidence in its tracked initialization lifecycle and never opens the
    // broker directly or cancels an admitted operation.
    let stopped = stop.subscribe();
    finish_iggy_transport_admission(
        ctx,
        rustok_events_module::open_iggy_transport_with_cleanup_evidence(config, &stopped).await,
    )
}

fn finish_iggy_transport_admission(
    ctx: &ServerRuntimeContext,
    outcome: std::result::Result<Option<Arc<IggyTransportHandle>>, IggyTransportOpenError>,
) -> Result<Arc<IggyTransportHandle>> {
    match outcome {
        Ok(Some(broker)) => Ok(broker),
        Ok(None) => Err(event_runtime_shutdown_error()),
        Err(error) => {
            match &error {
                IggyTransportOpenError::Open(_) => {}
                IggyTransportOpenError::CleanupFailed(_) => {
                    record_startup_cleanup_failure(ctx, "event_startup_cleanup_failed");
                }
                IggyTransportOpenError::CleanupTimedOut => {
                    record_startup_cleanup_failure(ctx, "event_startup_cleanup_timeout");
                }
            }
            Err(iggy_start_error(error))
        }
    }
}

pub(super) async fn prepare_journal(
    ctx: &ServerRuntimeContext,
    stop: &StopHandle,
    cache: &CacheService,
) -> Result<(EventRuntime, Box<dyn EventStartupRegistration>)> {
    let settings = ctx.settings();
    let channel_capacity = settings.events.channel_capacity;
    let delivery_profile = EventDeliveryProfile::Iggy;
    // The journal route is prepared before module workers are started. Do
    // not register broker obligations or install a notification intake
    // transport for an absent owner merely because its feature was compiled.
    #[cfg(feature = "mod-notifications")]
    let intake =
        crate::services::notification_outbox_intake_worker::outbox_intake_enabled_from_environment(
        );
    #[cfg(feature = "mod-notifications")]
    if intake {
        ctx.require_worker_owner("notifications", "Notification event intake")?;
    }
    let journal = settings.events.iggy_journal.as_ref().ok_or_else(|| {
        Error::BadRequest("iggy requires events.iggy_journal configuration".into())
    })?;
    let required_groups =
        crate::services::event_delivery_settings_service::required_iggy_consumer_groups(
            journal,
            Some(ctx),
        )?;
    let transport =
        rustok_events_module::journal_transport(ctx.db(), journal).map_err(iggy_start_error)?;
    let owner_receipt_retention = rustok_events_module::resolve_owner_receipt_retention(
        ctx.db(),
        &settings.events.outbox_retention,
    )?;
    if settings.runtime.runs_background_workers() {
        rustok_events_module::verify_outbox_drain_for_iggy(ctx.db())
            .await
            .map_err(iggy_start_error)?;
    }
    let replication = iggy_journal_replication(journal)?;
    let writer = TransactionalEventBus::new(transport.clone());
    let infrastructure =
        ControlPlaneInfrastructure::default().with_transactional_event_writer(Arc::new(writer));
    let projector = ModuleControlPlane::with_infrastructure(ctx.db_clone(), infrastructure)
        .artifact_event_projector(ArtifactEventDeliveryConfig::default())
        .map_err(iggy_start_error)?;
    let broker = open_configured_iggy(ctx, stop).await?;
    let admission = rustok_events_module::admit_iggy_publisher_route(
        &transport,
        &journal.publication,
        &broker,
        settings.runtime.runs_background_workers(),
        &required_groups,
    )
    .await;
    if let Err(error) = admission {
        settle_startup_cleanup(
            ctx,
            rustok_events_module::close_iggy_transport(&broker),
            Duration::from_secs(5),
        )
        .await;
        return Err(iggy_start_error(error));
    }
    if stop.is_stopping() {
        settle_startup_cleanup(
            ctx,
            rustok_events_module::close_iggy_transport(&broker),
            Duration::from_secs(5),
        )
        .await;
        return Err(event_runtime_shutdown_error());
    }
    let listener_bus = MemoryTransport::with_capacity(channel_capacity).event_bus();
    let delivery_runtime = ServerRuntimeContextLink::attached(ctx);
    let delivery_cache = cache.clone();
    #[cfg(feature = "mod-notifications")]
    let delivery_db = ctx.db_clone();

    let module_delivery = rustok_events_module::journal_module_delivery(
        ctx.db(),
        broker.clone(),
        listener_bus.clone(),
        move |downstream| {
            let downstream = with_delivery_effects(
                delivery_runtime.clone(),
                &delivery_cache,
                projector.clone(),
                downstream,
                EventDeliveryProfile::Iggy,
            );
            #[cfg(feature = "mod-notifications")]
            if intake {
                return crate::services::notification_outbox_intake_worker::with_notification_event_intake(
                            delivery_db.clone(), downstream,
                        );
            }
            downstream
        },
    );
    let journal_publisher = IggyJournalPublisherConfig {
        transport: transport.clone(),
        replication,
        broker: broker.clone(),
    };
    let iggy_mode = Some(broker.config().mode.clone());
    let iggy_consumer_runtime =
        IggyConsumerRuntime::new_journal(Arc::clone(&broker), ctx.db_clone());
    let registration = IggyStartup {
        broker,
        module_delivery,
        journal_publisher: Some(journal_publisher),
    };
    let runtime = EventRuntime {
        delivery_profile,
        iggy_mode,
        iggy_consumer_runtime: Some(iggy_consumer_runtime),
        transport,
        listener_bus,
        relay_config: None,
        outbox_retention: None,
        owner_receipt_retention,
        channel_capacity,
        relay_fallback_active: false,
    };
    Ok((runtime, Box::new(registration)))
}

pub(super) struct LegacyOutbox {
    pub(super) transport: Arc<dyn EventTransport>,
    pub(super) listeners: EventBus,
    pub(super) projector: SeaOrmArtifactEventSubscriptionProjector,
    pub(super) policy: RelayConfig,
    pub(super) retention: Option<OutboxRetentionRuntimeConfig>,
}

pub(super) async fn prepare_legacy(
    ctx: &ServerRuntimeContext,
    stop: &StopHandle,
    cache: &CacheService,
    outbox: LegacyOutbox,
) -> Result<(EventRuntime, Box<dyn EventStartupRegistration>)> {
    let listener_bus = outbox.listeners;
    let artifact_projector = outbox.projector;
    let (relay, iggy_mode, iggy_consumer_runtime, module_delivery, broker) = {
        let iggy_transport = open_configured_iggy(ctx, stop).await?;
        let iggy_mode = iggy_transport.config().mode.clone();
        let iggy_consumer_runtime = IggyConsumerRuntime::new(Arc::clone(&iggy_transport));
        // Durable inbound consumers must reuse the exact configured connector.
        // Creating another bundled transport would start a second native broker
        // process on the same ports and split lifecycle ownership. Register it only
        // after the rest of event-runtime construction succeeds.
        let broker = Arc::clone(&iggy_transport);

        let delivery_runtime = ServerRuntimeContextLink::attached(ctx);
        let delivery_cache = cache.clone();
        let (relay, delivery) = rustok_events_module::legacy_iggy_relay(
            ctx.db(),
            iggy_transport,
            listener_bus.clone(),
            move |downstream| {
                with_delivery_effects(
                    delivery_runtime.clone(),
                    &delivery_cache,
                    artifact_projector.clone(),
                    downstream,
                    EventDeliveryProfile::OutboxIggy,
                )
            },
        );
        (relay, iggy_mode, iggy_consumer_runtime, delivery, broker)
    };
    let settings = ctx.settings();
    let runtime = EventRuntime {
        delivery_profile: EventDeliveryProfile::OutboxIggy,
        iggy_mode: Some(iggy_mode),
        iggy_consumer_runtime: Some(iggy_consumer_runtime),
        transport: outbox.transport,
        listener_bus,
        relay_config: Some(RelayRuntimeConfig::new(
            Duration::from_millis(settings.events.relay_interval_ms),
            relay,
            outbox.policy,
        )),
        outbox_retention: outbox.retention,
        owner_receipt_retention: None,
        channel_capacity: settings.events.channel_capacity,
        relay_fallback_active: false,
    };
    Ok((
        runtime,
        Box::new(IggyStartup {
            broker,
            module_delivery,
            journal_publisher: None,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn events_connector_open_failure_does_not_report_a_failed_close() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let result = finish_iggy_transport_admission(
            &ctx,
            Err(IggyTransportOpenError::Open(rustok_core::Error::External(
                "open refused".into(),
            ))),
        );
        assert!(result.err().unwrap().to_string().contains("open refused"));
        assert!(!StopHandle::ensure(&ctx).is_stopping());
        crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn events_connector_cleanup_evidence_reaches_host_shutdown() {
        for error in [
            IggyTransportOpenError::CleanupFailed(rustok_core::Error::External(
                "close refused".into(),
            )),
            IggyTransportOpenError::CleanupTimedOut,
        ] {
            let ctx = ServerRuntimeContext::new(
                sea_orm::DatabaseConnection::default(),
                crate::common::settings::RustokSettings::default(),
            );
            let result = finish_iggy_transport_admission(&ctx, Err(error));
            assert!(result.is_err());
            assert!(StopHandle::ensure(&ctx).is_stopping());
            let shutdown = crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
                .await
                .expect_err("incomplete Events cleanup must remain visible to the host");
            assert!(
                shutdown
                    .to_string()
                    .contains("event startup resource cleanup")
            );
        }
    }
}
