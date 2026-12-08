use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::error::{Error, Result};
use async_trait::async_trait;
use futures_util::FutureExt;
use rustok_api::{PortActor, PortContext};
use rustok_cache::CacheService;
#[cfg(test)]
use rustok_core::events::ContractEventWriteOnceError;
use rustok_core::events::{
    EventBus, EventEnvelope, EventTransport, MemoryTransport, ReliabilityLevel,
    TransactionalEventBus,
};
use rustok_events::ContractEventEnvelope;
#[cfg(test)]
use rustok_events::ContractEventPayload;
use rustok_iggy::IggyTransport;
use rustok_iggy::postgres_journal::{
    JOURNAL_MODULE_GROUP, PostgresEventJournal, PostgresJournalTransport, ReplicationConfig,
    TlsConfig,
};
use rustok_modules::{
    ArtifactEventDeliveryConfig, ArtifactEventProjectionTransport, ControlPlaneInfrastructure,
    ModuleControlPlane, SeaOrmArtifactEventSubscriptionProjector,
};
use rustok_outbox::{
    IggyBrokerDelivery, IggyCutover, MAX_OUTBOX_RETENTION_BATCH_SIZE, OutboxRelay, OutboxRelayPort,
    OutboxRelayRunOnceRequest, RelayConfig,
};
#[cfg(test)]
use rustok_telemetry::metrics::{OutboxIggyStage, measure_outbox_iggy_stage};
use tokio::task::JoinHandle;

use crate::common::settings::{EventDeliveryProfile, IggyJournalSettings, RustokSettings};
use crate::services::app_lifecycle::DirectWorkerRegistrationLock;
use crate::services::event_bus::shared_event_transport;
use crate::services::event_delivery_settings_service::EventDeliverySettingsService;
use crate::services::iggy_module_delivery_worker::{
    IggyJournalPublisherConfig, IggyModuleDeliveryConfig, IggyModuleDeliveryRoute,
};
use crate::services::outbox_retention_worker::OwnerReceiptRetentionRuntimeConfig;
use crate::services::rbac_cache_invalidation::start_rbac_cache_invalidation_listener;
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::stop_handle::{
    StopHandle, await_worker_startup_or_stop, may_admit_next_worker_operation,
    wait_for_worker_retry_or_stop,
};
use crate::services::tenant_cache_generation::{
    TenantCacheGenerationTransport, start_tenant_cache_generation_listener,
};
use crate::services::tenant_generation_delivery_gate::TenantGenerationDeliveryGate;

static OUTBOX_RELAY_SUPERVISOR_RESTART_TOTAL: AtomicU64 = AtomicU64::new(0);
static EVENT_LOCAL_DELIVERY_FAILURE_TOTAL: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct EventRuntime {
    pub delivery_profile: EventDeliveryProfile,
    pub iggy_mode: Option<rustok_iggy::config::IggyMode>,
    pub transport: Arc<dyn EventTransport>,
    /// Events accepted by the configured transport are delivered to module listeners on this bus.
    /// This is deliberately separate from the outbound publisher bus to avoid relay-to-outbox loops.
    pub listener_bus: EventBus,
    pub relay_config: Option<RelayRuntimeConfig>,
    /// Present when delivered-event retention is enabled for this deployment.
    pub outbox_retention: Option<OutboxRetentionRuntimeConfig>,
    /// Shared command-receipt maintenance when the delivery path is standalone Iggy.
    pub owner_receipt_retention: Option<OwnerReceiptRetentionRuntimeConfig>,
    pub channel_capacity: usize,
    pub relay_fallback_active: bool,
}

impl EventRuntime {
    pub(crate) fn outbox_queue_observer(
        &self,
        db: &sea_orm::DatabaseConnection,
    ) -> Option<rustok_events_module::OutboxQueueObserver> {
        rustok_events_module::OutboxQueueObserver::for_transport(db, self.transport.as_ref())
    }

    pub(crate) async fn check_transport_readiness(
        &self,
        ctx: &ServerRuntimeContext,
    ) -> std::result::Result<(), String> {
        if self.relay_fallback_active {
            return Err(
                "event relay target is degraded: fallback-to-memory mode is active".to_string(),
            );
        }
        if self.delivery_profile != EventDeliveryProfile::Iggy {
            return Ok(());
        }

        let publisher = ctx
            .shared_get::<IggyJournalPublisherConfig>()
            .ok_or_else(|| "Iggy journal is not initialized".to_string())?;
        let [publication] = publisher.replication.publication.names() else {
            return Err("Iggy journal publication is invalid".to_string());
        };
        let bound = publisher
            .transport
            .verify_publisher_route(publication, &publisher.broker)
            .await
            .map_err(|error| {
                tracing::debug!(%error, "Iggy journal readiness check failed");
                "Iggy journal or broker route is unavailable".to_string()
            })?;
        bound
            .then_some(())
            .ok_or_else(|| "Iggy journal has no admitted broker".to_string())
    }
}

#[derive(Clone)]
pub struct RelayRuntimeConfig {
    pub interval: Duration,
    pub relay: OutboxRelay,
}

/// Resolved retention configuration: absent when retention is disabled, so the
/// readiness layer can distinguish "worker not required" from "worker stopped".
pub type OutboxRetentionRuntimeConfig =
    crate::services::outbox_retention_worker::OutboxRetentionRuntimeConfig;

/// Upper bound of the configurable retention window.
///
/// A delivered-event window longer than ten years is not a retention policy but
/// unbounded table growth, so the bound is rejected at boot instead of silently
/// keeping every delivered row forever.
const MAX_OUTBOX_RETENTION_DAYS: u64 = 3_650;
const MAX_OUTBOX_RETENTION_INTERVAL_SECONDS: u64 = 86_400;
const UNPUBLISHED_IGGY_SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutboxRelaySupervisorMetricsSnapshot {
    pub restart_total: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EventLocalDeliveryMetricsSnapshot {
    pub failure_total: u64,
}

pub fn outbox_relay_supervisor_metrics_snapshot() -> OutboxRelaySupervisorMetricsSnapshot {
    OutboxRelaySupervisorMetricsSnapshot {
        restart_total: OUTBOX_RELAY_SUPERVISOR_RESTART_TOTAL.load(Ordering::Relaxed),
    }
}

pub fn event_local_delivery_metrics_snapshot() -> EventLocalDeliveryMetricsSnapshot {
    EventLocalDeliveryMetricsSnapshot {
        failure_total: EVENT_LOCAL_DELIVERY_FAILURE_TOTAL.load(Ordering::Relaxed),
    }
}

/// Serialize initialization of the complete delivery graph per host.
#[derive(Clone, Default)]
pub(crate) struct EventRuntimeInitializationLock(Arc<tokio::sync::Mutex<()>>);

impl EventRuntimeInitializationLock {
    pub(crate) fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }

    pub(crate) async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.0.lock().await
    }
}

fn event_runtime_shutdown_error() -> Error {
    Error::Message("server shutdown started during event runtime initialization".to_string())
}

fn iggy_start_error(error: impl std::fmt::Display) -> Error {
    Error::BadRequest(format!("Iggy event runtime admission failed: {error}"))
}

pub(crate) fn iggy_journal_replication(
    settings: &IggyJournalSettings,
) -> Result<ReplicationConfig> {
    if [&settings.host, &settings.user, &settings.database]
        .iter()
        .any(|value| value.trim().is_empty() || value.trim() != *value)
        || settings.port == 0
        || (settings.disable_tls && settings.tls_ca_file.is_some())
    {
        return Err(iggy_start_error(
            "invalid PostgreSQL replication connection settings",
        ));
    }
    let password = settings
        .password_env
        .as_ref()
        .map(|name| {
            std::env::var(name).map_err(|_| {
                iggy_start_error("replication password environment variable is unavailable")
            })
        })
        .transpose()?
        .unwrap_or_default();
    let tls = if settings.disable_tls {
        TlsConfig::disabled()
    } else {
        TlsConfig::verify_full(settings.tls_ca_file.clone())
    };
    let mut replication = ReplicationConfig::new(
        &settings.host,
        &settings.user,
        password,
        &settings.database,
        &settings.slot,
        settings.publication.clone(),
    )
    .with_tls(tls);
    replication.port = settings.port;
    Ok(replication)
}

async fn open_configured_iggy(
    ctx: &ServerRuntimeContext,
    stop: &StopHandle,
) -> Result<Arc<IggyTransport>> {
    let config = await_worker_startup_or_stop(
        stop,
        crate::services::iggy_connector_settings_service::IggyConnectorSettingsService::resolved_config(ctx),
    )
    .await
    .ok_or_else(event_runtime_shutdown_error)?
    .map_err(iggy_start_error)?;
    let broker = Arc::new(IggyTransport::new(config).await.map_err(iggy_start_error)?);
    if stop.is_stopping() {
        shutdown_unpublished_iggy(Some(&broker)).await;
        return Err(event_runtime_shutdown_error());
    }
    Ok(broker)
}

async fn verify_empty_journal_stream(broker: &IggyTransport) -> rustok_core::Result<()> {
    use rustok_iggy::producer::event_topic;
    let topics: std::collections::BTreeSet<_> = rustok_events::event_schemas()
        .map(|schema| event_topic(schema.event_type))
        .collect();
    for topic in topics {
        broker
            .open_persistent_contract_consumer_group(JOURNAL_MODULE_GROUP, topic)
            .await?
            .shutdown()
            .await?;
        let boundary = broker
            .capture_cutover_boundary(JOURNAL_MODULE_GROUP, topic)
            .await?;
        if boundary.offsets().values().any(Option::is_some) {
            return Err(rustok_core::Error::Validation(
                "First journal activation requires an empty dedicated Iggy stream".into(),
            ));
        }
    }
    Ok(())
}

/// A bound journal can contain committed events that are absent from Outbox.
/// Starting an Outbox profile after that point requires a reverse cutover.
pub(crate) async fn iggy_journal_is_bound<'db, C>(db: &'db C) -> Result<bool>
where
    C: sea_orm::ConnectionTrait,
    &'db C: sea_orm_migration::connection::IntoSchemaManagerConnection<'db>,
{
    use sea_orm::{DbBackend, Statement};

    if db.get_database_backend() != DbBackend::Postgres
        || PostgresEventJournal::is_retired(db).await?
        || !sea_orm_migration::SchemaManager::new(db)
            .has_table("iggy_journal_checkpoint")
            .await?
    {
        return Ok(false);
    }
    Ok(db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT 1 FROM iggy_journal_checkpoint WHERE broker_route IS NOT NULL LIMIT 1",
        ))
        .await?
        .is_some())
}

pub(crate) async fn verify_outbox_drain_for_iggy(db: &sea_orm::DatabaseConnection) -> Result<()> {
    if sea_orm_migration::SchemaManager::new(db)
        .has_table("sys_events")
        .await?
    {
        IggyCutover::verify_standalone_drain(db).await?;
    }
    Ok(())
}

pub(crate) fn outbox_relay_config(settings: &RustokSettings) -> RelayConfig {
    let events = &settings.events;
    let retry = &events.relay_retry_policy;
    RelayConfig {
        batch_size: events.relay_batch_size,
        max_attempts: if events.dlq.enabled {
            events.dlq.max_attempts
        } else {
            retry.max_attempts
        },
        backoff_base: Duration::from_millis(retry.base_backoff_ms),
        backoff_max: Duration::from_millis(retry.max_backoff_ms),
        max_concurrency: events.relay_max_concurrency,
        claim_ttl: Duration::from_millis(events.relay_claim_ttl_ms),
        // Leave settlement time inside the lease and cap publication at 30s.
        publish_timeout: Duration::from_millis((events.relay_claim_ttl_ms / 2).clamp(1, 30_000)),
        ..RelayConfig::default()
    }
}

/// A registry-only host shares the database writer but starts no delivery
/// workers. A bound journal remains authoritative across processes even when
/// this process still has the default Outbox bootstrap settings.
pub(crate) async fn registry_event_transport(
    ctx: &ServerRuntimeContext,
) -> Result<Arc<dyn EventTransport>> {
    let desired = EventDeliverySettingsService::desired_profile(ctx)
        .await
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let transport = rustok_events_module::database_transport(ctx.db()).await?;
    if desired == EventDeliveryProfile::Iggy
        && transport.reliability_level() != ReliabilityLevel::Streaming
    {
        return Err(iggy_start_error(
            "start the Iggy journal worker and bind its broker before starting the registry host",
        ));
    }
    Ok(transport)
}

pub async fn build_event_runtime(ctx: &ServerRuntimeContext) -> Result<EventRuntime> {
    let stop = StopHandle::ensure(ctx);
    let initialization = EventRuntimeInitializationLock::ensure(ctx);
    let _guard = await_worker_startup_or_stop(&stop, initialization.lock())
        .await
        .ok_or_else(event_runtime_shutdown_error)?;

    // Desired policy applies only after a controlled restart. Do not replace
    // a live relay, its listener bus or its connector during a bootstrap retry.
    if let Some(runtime) = ctx.shared_get::<Arc<EventRuntime>>() {
        return Ok((*runtime).clone());
    }

    let settings = ctx.settings();
    let delivery_profile =
        await_worker_startup_or_stop(&stop, EventDeliverySettingsService::desired_profile(ctx))
            .await
            .ok_or_else(event_runtime_shutdown_error)?
            .map_err(|error| Error::BadRequest(error.to_string()))?;
    let channel_capacity = settings.events.channel_capacity;
    let cache = ctx.shared_get::<CacheService>().ok_or_else(|| {
        Error::BadRequest("CacheService must be initialized before the event runtime".to_string())
    })?;

    // Build and validate the complete delivery runtime before starting any
    // cache/listener workers. In particular, an unavailable configured Iggy
    // deployment or an invalid artifact projector must not leave detached
    // listeners running after bootstrap has failed.
    let mut iggy_transport_handle: Option<Arc<IggyTransport>> = None;
    let mut iggy_module_delivery = None;
    let mut journal_publisher = None;
    let runtime = match delivery_profile {
        EventDeliveryProfile::Iggy => {
            let journal = settings.events.iggy_journal.as_ref().ok_or_else(|| {
                Error::BadRequest("iggy requires events.iggy_journal configuration".into())
            })?;
            let transport = Arc::new(
                PostgresJournalTransport::new(
                    ctx.db_clone(),
                    PostgresEventJournal::new(&journal.slot).map_err(iggy_start_error)?,
                )
                .map_err(iggy_start_error)?,
            );
            let owner_receipt_retention =
                resolve_owner_receipt_retention(ctx, &settings.events.outbox_retention)?;
            if settings.runtime.runs_background_workers() {
                verify_outbox_drain_for_iggy(ctx.db())
                    .await
                    .map_err(iggy_start_error)?;
            }
            let replication = iggy_journal_replication(journal)?;
            let writer = TransactionalEventBus::new(transport.clone());
            let infrastructure = ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(writer));
            let projector = ModuleControlPlane::with_infrastructure(ctx.db_clone(), infrastructure)
                .artifact_event_projector(ArtifactEventDeliveryConfig::default())
                .map_err(iggy_start_error)?;
            let broker = open_configured_iggy(ctx, &stop).await?;
            let admission = async {
                let bound = transport
                    .verify_publisher_route(&journal.publication, &broker)
                    .await?;
                if !bound {
                    if !settings.runtime.runs_background_workers() {
                        return Err(rustok_core::Error::Validation(
                            "Start the Iggy journal worker before serving traffic".into(),
                        ));
                    }
                    verify_empty_journal_stream(&broker).await?;
                }
                Ok(())
            }
            .await;
            if let Err(error) = admission {
                shutdown_unpublished_iggy(Some(&broker)).await;
                return Err(iggy_start_error(error));
            }
            let listener_bus = MemoryTransport::with_capacity(channel_capacity).event_bus();
            let delivery_ctx = ctx.clone();
            let delivery_cache = cache.clone();
            #[cfg(feature = "mod-notifications")]
            let intake = crate::services::notification_outbox_intake_worker::outbox_intake_enabled_from_environment();
            iggy_module_delivery = Some(IggyModuleDeliveryConfig {
                db: ctx.db_clone(),
                route: IggyModuleDeliveryRoute::Journal {
                    broker: broker.clone(),
                    group: JOURNAL_MODULE_GROUP.into(),
                },
                listeners: listener_bus.clone(),
                decorate: Arc::new(move |downstream| {
                    let downstream = with_delivery_effects(
                        &delivery_ctx,
                        &delivery_cache,
                        projector.clone(),
                        downstream,
                        EventDeliveryProfile::Iggy,
                    );
                    #[cfg(feature = "mod-notifications")]
                    if intake {
                        return crate::services::notification_outbox_intake_worker::with_notification_event_intake(
                            delivery_ctx.db_clone(), downstream,
                        );
                    }
                    downstream
                }),
            });
            journal_publisher = Some(IggyJournalPublisherConfig {
                transport: transport.clone(),
                replication,
                broker: broker.clone(),
            });
            let iggy_mode = Some(broker.config().mode.clone());
            iggy_transport_handle = Some(broker);
            EventRuntime {
                delivery_profile,
                iggy_mode,
                transport,
                listener_bus,
                relay_config: None,
                outbox_retention: None,
                owner_receipt_retention,
                channel_capacity,
                relay_fallback_active: false,
            }
        }
        EventDeliveryProfile::Outbox | EventDeliveryProfile::OutboxIggy => {
            if iggy_journal_is_bound(ctx.db()).await? {
                return Err(Error::BadRequest(
                    "The Iggy journal is bound. An Outbox profile requires a reverse cutover."
                        .into(),
                ));
            }
            // Validate local DB-backed components before connecting/starting the external
            // Iggy transport. A bad retention policy or artifact projector must not leave
            // a broker process or connector alive after bootstrap fails.
            let outbox_retention =
                resolve_outbox_retention(ctx, &settings.events.outbox_retention)?;
            let relay_policy_config = outbox_relay_config(settings);
            relay_policy_config
                .verify_execution_admission(&ctx.db_clone())
                .await
                .map_err(|error| Error::BadRequest(error.to_string()))?;
            // Execution-policy admission can write durable state. Let it
            // settle, but do not start the transport if stop arrived meanwhile.
            if stop.is_stopping() {
                return Err(event_runtime_shutdown_error());
            }
            let artifact_projector = ModuleControlPlane::new(ctx.db_clone())
                .artifact_event_projector(ArtifactEventDeliveryConfig::default())
                .map_err(|error| {
                    Error::BadRequest(format!(
                        "Failed to initialize durable artifact event projection: {error}"
                    ))
                })?;
            // Early publishers may already have initialized the durable outbox.
            let outbox_transport = shared_event_transport(ctx);
            if !outbox_transport.supports_transactional_writes()
                || outbox_transport.reliability_level() != ReliabilityLevel::Outbox
            {
                return Err(Error::BadRequest(
                    "registered event transport is not a transactional outbox".to_string(),
                ));
            }
            let local = MemoryTransport::with_capacity(channel_capacity);
            let listener_bus = local.event_bus();
            let (relay, iggy_mode) = if delivery_profile == EventDeliveryProfile::Outbox {
                if settings.runtime.runs_background_workers() {
                    await_worker_startup_or_stop(&stop, IggyCutover::verify_local_resume(ctx.db()))
                        .await
                        .ok_or_else(event_runtime_shutdown_error)?
                        .map_err(|error| Error::BadRequest(error.to_string()))?;
                }
                let target = with_delivery_effects(
                    ctx,
                    &cache,
                    artifact_projector,
                    Arc::new(LocalEventDeliveryTransport { local }),
                    EventDeliveryProfile::Outbox,
                );
                (
                    OutboxRelay::new(ctx.db_clone(), target).with_delivery_route("server-local"),
                    None,
                )
            } else {
                let iggy_transport = open_configured_iggy(ctx, &stop).await?;
                let iggy_mode = iggy_transport.config().mode.clone();
                // Durable inbound consumers must reuse the exact configured connector.
                // Creating another bundled transport would start a second native broker
                // process on the same ports and split lifecycle ownership. Register it only
                // after the rest of event-runtime construction succeeds.
                iggy_transport_handle = Some(Arc::clone(&iggy_transport));
                let legacy_route = format!(
                    "server-iggy-fanout:{}",
                    iggy_transport.admitted_route_fingerprint()
                );
                let target = Arc::new(IggyBrokerDelivery::new(
                    iggy_transport,
                    "server-iggy-broker",
                ));
                let route = target.delivery_route().to_owned();
                let delivery_ctx = ctx.clone();
                let delivery_cache = cache.clone();
                iggy_module_delivery = Some(IggyModuleDeliveryConfig {
                    db: ctx.db_clone(),
                    route: IggyModuleDeliveryRoute::Outbox {
                        target: target.clone(),
                        legacy_route,
                    },
                    listeners: listener_bus.clone(),
                    decorate: Arc::new(move |downstream| {
                        with_delivery_effects(
                            &delivery_ctx,
                            &delivery_cache,
                            artifact_projector.clone(),
                            downstream,
                            EventDeliveryProfile::OutboxIggy,
                        )
                    }),
                });
                (
                    OutboxRelay::new_broker_only(ctx.db_clone(), target).with_delivery_route(route),
                    Some(iggy_mode),
                )
            };
            let relay_config = RelayRuntimeConfig {
                interval: Duration::from_millis(settings.events.relay_interval_ms),
                relay: relay.with_config(relay_policy_config),
            };

            EventRuntime {
                delivery_profile,
                iggy_mode,
                transport: outbox_transport,
                listener_bus,
                relay_config: Some(relay_config),
                outbox_retention,
                owner_receipt_retention: None,
                channel_capacity,
                relay_fallback_active: false,
            }
        }
    };

    if let Some(config) = runtime
        .relay_config
        .as_ref()
        .filter(|_| settings.runtime.runs_background_workers())
    {
        let verification = await_worker_startup_or_stop(&stop, config.relay.verify_startup_route())
            .await
            .ok_or_else(event_runtime_shutdown_error)
            .and_then(|result| result.map_err(|error| Error::BadRequest(error.to_string())));
        if let Err(error) = verification {
            shutdown_unpublished_iggy(iggy_transport_handle.as_ref()).await;
            return Err(error);
        }
    }

    // All fallible transport/projector/configuration work has completed. Start the
    // generation listeners before returning the runtime, so no relay can publish into
    // an unobserved cache-generation channel.
    if let Err(error) = start_tenant_cache_generation_listener(ctx, cache.clone()).await {
        shutdown_unpublished_iggy(iggy_transport_handle.as_ref()).await;
        return Err(error.into());
    }
    if let Err(error) = start_rbac_cache_invalidation_listener(ctx, cache.clone()).await {
        let tasks =
            crate::services::tenant_cache_generation::take_listener_tasks_for_shutdown(ctx).await;
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            if let Err(join_err) = task.await
                && !join_err.is_cancelled()
            {
                tracing::warn!(
                    failure_code = "tenant_cache_generation_listener_join_failed",
                    "Aborted tenant cache generation task failed unexpectedly"
                );
            }
        }
        shutdown_unpublished_iggy(iggy_transport_handle.as_ref()).await;
        return Err(error);
    }
    crate::services::cache_redis_status_monitor::start_cache_redis_status_monitor(
        ctx,
        cache.clone(),
    )
    .await;

    if !publish_event_runtime(
        ctx,
        &stop,
        &runtime,
        iggy_transport_handle.as_ref(),
        iggy_module_delivery,
        journal_publisher,
    ) {
        shutdown_unpublished_iggy(iggy_transport_handle.as_ref()).await;
        return Err(event_runtime_shutdown_error());
    }
    Ok(runtime)
}

fn publish_event_runtime(
    ctx: &ServerRuntimeContext,
    stop: &StopHandle,
    runtime: &EventRuntime,
    transport: Option<&Arc<IggyTransport>>,
    module_delivery: Option<IggyModuleDeliveryConfig>,
    journal_publisher: Option<IggyJournalPublisherConfig>,
) -> bool {
    // The async initialization barrier is bounded during shutdown. Use the
    // same synchronous gate as the shutdown take for final publication, even
    // if that barrier expired. Never hold it during I/O or connector cleanup.
    let registration = DirectWorkerRegistrationLock::ensure(ctx);
    let _guard = registration
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stop.is_stopping() {
        return false;
    }
    if let Some(transport) = transport {
        ctx.shared_insert(Arc::clone(transport));
    }
    if let Some(config) = module_delivery {
        ctx.shared_insert(config);
    }
    if let Some(config) = journal_publisher {
        ctx.shared_insert(config);
    }
    // Publish the graph last so its consumers also see its prerequisites.
    ctx.shared_insert(runtime.transport.clone());
    ctx.shared_insert(Arc::new(runtime.clone()));
    true
}

async fn shutdown_unpublished_iggy(transport: Option<&Arc<IggyTransport>>) {
    let Some(transport) = transport else {
        return;
    };
    match tokio::time::timeout(UNPUBLISHED_IGGY_SHUTDOWN_GRACE, transport.shutdown()).await {
        Ok(Ok(())) => {}
        Ok(Err(_)) => tracing::warn!(
            failure_code = "event_runtime_unpublished_iggy_shutdown_failed",
            "Failed to shut down unpublished Iggy transport"
        ),
        Err(_) => tracing::warn!(
            failure_code = "event_runtime_unpublished_iggy_shutdown_timeout",
            "Unpublished Iggy transport shutdown exceeded startup cleanup grace"
        ),
    }
}

/// Turns the configured retention policy into the worker's runtime shape.
///
/// Returns `None` when retention is disabled: the outbox then keeps every
/// delivered row and readiness does not report a missing retention worker.
fn resolve_outbox_retention(
    ctx: &ServerRuntimeContext,
    settings: &crate::common::settings::OutboxRetentionSettings,
) -> Result<Option<OutboxRetentionRuntimeConfig>> {
    let Some(receipts) = resolve_owner_receipt_retention(ctx, settings)? else {
        return Ok(None);
    };

    if settings.retention_days == 0 || settings.retention_days > MAX_OUTBOX_RETENTION_DAYS {
        return Err(Error::BadRequest(format!(
            "events.outbox_retention.retention_days must be between 1 and {MAX_OUTBOX_RETENTION_DAYS}"
        )));
    }
    if settings.failed_retention_days > MAX_OUTBOX_RETENTION_DAYS {
        return Err(Error::BadRequest(format!(
            "events.outbox_retention.failed_retention_days must be between 0 (keep forever) and {MAX_OUTBOX_RETENTION_DAYS}"
        )));
    }
    let retention = rustok_outbox::OutboxRetentionConfig {
        retention: chrono::Duration::days(i64::try_from(settings.retention_days).map_err(
            |_| Error::BadRequest("outbox retention window is out of range".to_string()),
        )?),
        batch_size: receipts.batch_size,
        failed_retention: (settings.failed_retention_days > 0)
            .then(|| chrono::Duration::days(settings.failed_retention_days as i64)),
        receipt_retention: receipts.window,
    };
    retention.validate().map_err(|error| {
        Error::BadRequest(format!(
            "outbox retention configuration is invalid: {error}"
        ))
    })?;

    Ok(Some(OutboxRetentionRuntimeConfig {
        interval: receipts.interval,
        retention: rustok_outbox::OutboxRetention::new(receipts.db).with_config(retention),
    }))
}

fn resolve_owner_receipt_retention(
    ctx: &ServerRuntimeContext,
    settings: &crate::common::settings::OutboxRetentionSettings,
) -> Result<Option<OwnerReceiptRetentionRuntimeConfig>> {
    if !settings.enabled {
        return Ok(None);
    }
    if settings.batch_size == 0 || settings.batch_size > MAX_OUTBOX_RETENTION_BATCH_SIZE {
        return Err(Error::BadRequest(format!(
            "events.outbox_retention.batch_size must be between 1 and {MAX_OUTBOX_RETENTION_BATCH_SIZE}"
        )));
    }
    if !(1..=MAX_OUTBOX_RETENTION_INTERVAL_SECONDS).contains(&settings.interval_seconds) {
        return Err(Error::BadRequest(format!(
            "events.outbox_retention.interval_seconds must be between 1 and {MAX_OUTBOX_RETENTION_INTERVAL_SECONDS}"
        )));
    }
    if settings.receipt_retention_days > MAX_OUTBOX_RETENTION_DAYS {
        return Err(Error::BadRequest(format!(
            "events.outbox_retention.receipt_retention_days must be between 0 (keep forever) and {MAX_OUTBOX_RETENTION_DAYS}"
        )));
    }
    Ok(Some(OwnerReceiptRetentionRuntimeConfig {
        db: ctx.db_clone(),
        interval: Duration::from_secs(settings.interval_seconds),
        window: (settings.receipt_retention_days > 0)
            .then(|| chrono::Duration::days(settings.receipt_retention_days as i64)),
        batch_size: settings.batch_size,
    }))
}

fn with_delivery_effects(
    ctx: &ServerRuntimeContext,
    cache: &CacheService,
    projector: SeaOrmArtifactEventSubscriptionProjector,
    downstream: Arc<dyn EventTransport>,
    _profile: EventDeliveryProfile,
) -> Arc<dyn EventTransport> {
    // Keep cache fencing and artifact projection on the side whose acknowledgement
    // represents completed local delivery. Root and sealed events use the same chain.
    let projected = Arc::new(ArtifactEventProjectionTransport::new(projector, downstream));
    let gate = TenantGenerationDeliveryGate::new(projected, ctx.clone(), cache.clone());
    #[cfg(feature = "mod-pages")]
    let gate = if _profile == EventDeliveryProfile::OutboxIggy {
        gate.with_pages_drain()
    } else {
        gate
    };
    Arc::new(TenantCacheGenerationTransport::new(
        Arc::new(gate),
        cache.clone(),
    ))
}

pub fn spawn_outbox_relay_worker(
    config: RelayRuntimeConfig,
    stop_rx: tokio::sync::watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(supervise_outbox_relay(
        stop_rx,
        config.interval,
        move || {
            let relay = config.relay.clone();
            async move {
                if let Err(error) = OutboxRelayPort::process_pending_once(
                    &relay,
                    outbox_relay_worker_context(),
                    OutboxRelayRunOnceRequest {
                        max_batch_hint: None,
                    },
                )
                .await
                {
                    tracing::error!(
                        kind = ?error.kind,
                        code = %error.code,
                        retryable = error.retryable,
                        "Relay processing error"
                    );
                }
            }
        },
    ))
}

/// Own each admitted pass in the supervisor task itself. Graceful shutdown
/// never races the pass against the stop watch; forced abort drops the pass
/// with its owner rather than detaching a second task.
async fn supervise_outbox_relay<F, Fut>(
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
    interval: Duration,
    mut process: F,
) where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut previous_panic = None;
    loop {
        if !may_admit_next_worker_operation(&stop_rx) {
            if let Some(panic) = previous_panic {
                tracing::error!(
                    failure_code = "outbox_relay_shutdown_join_failed",
                    "Outbox relay pass panicked before shutdown completed"
                );
                // Propagate the original unwind, not a new panic.
                std::panic::resume_unwind(panic);
            }
            return;
        }

        // Only a newly admitted pass supersedes a prior failed pass.
        drop(previous_panic.take());
        tracing::debug!(worker = "outbox_relay", "Outbox relay pass starting");
        // Construct and poll the pass inside the unwind boundary.
        let outcome = std::panic::AssertUnwindSafe(async { process().await })
            .catch_unwind()
            .await;
        match outcome {
            Ok(()) => {
                if wait_for_worker_retry_or_stop(
                    OutboxRelay::next_poll_delay(interval),
                    &mut stop_rx,
                )
                .await
                {
                    return;
                }
            }
            Err(panic) => {
                previous_panic = Some(panic);
                if may_admit_next_worker_operation(&stop_rx) {
                    OUTBOX_RELAY_SUPERVISOR_RESTART_TOTAL.fetch_add(1, Ordering::Relaxed);
                    tracing::error!(
                        failure_code = "outbox_relay_worker_panicked",
                        "Outbox relay pass panicked; restarting in 5s"
                    );
                    if wait_for_worker_retry_or_stop(Duration::from_secs(5), &mut stop_rx).await {
                        // The next loop check propagates the retained unwind.
                        continue;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod outbox_relay_shutdown_tests {
    use super::*;
    use sea_orm::{Database, EntityTrait, Set};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use std::sync::Mutex;
    use tokio::sync::oneshot;
    use uuid::Uuid;

    struct BlockingDelivery {
        started: Mutex<Option<oneshot::Sender<()>>>,
        complete: Mutex<Option<oneshot::Receiver<()>>>,
    }

    #[async_trait::async_trait]
    impl EventTransport for BlockingDelivery {
        async fn publish(&self, _envelope: EventEnvelope) -> rustok_core::Result<()> {
            let started = self.started.lock().expect("started lock").take();
            if let Some(started) = started {
                started.send(()).expect("notify dispatch start");
            }
            let complete = self
                .complete
                .lock()
                .expect("complete lock")
                .take()
                .expect("one dispatched event");
            complete.await.expect("permit external delivery completion");
            Ok(())
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::InMemory
        }

        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    #[tokio::test]
    async fn closed_stop_watch_rejects_relay_pass_before_first_poll() {
        let (stop, stop_rx) = StopHandle::new();
        drop(stop);
        let worker = tokio::spawn(supervise_outbox_relay(
            stop_rx,
            Duration::from_millis(5),
            || async { panic!("closed stop watch admitted a pass") },
        ));
        tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .expect("closed watch stops worker")
            .expect("no pass was admitted");
    }

    #[tokio::test]
    async fn relay_pass_panic_during_stop_is_visible_to_joiner() {
        let (stop, stop_rx) = StopHandle::new();
        let (started_tx, started_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let mut pass = Some((started_tx, release_rx));
        let worker = tokio::spawn(supervise_outbox_relay(
            stop_rx,
            Duration::from_millis(5),
            move || {
                let (started, release) = pass.take().expect("only one pass");
                async move {
                    started.send(()).expect("pass started");
                    release.await.expect("release admitted pass");
                    panic!("simulated pass failure");
                }
            },
        ));
        started_rx.await.expect("pass admitted");
        stop.stop().await;
        release_tx.send(()).expect("pass remains owned during stop");
        let error = tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .expect("worker exits")
            .expect_err("panicked pass must not report graceful completion");
        assert!(error.is_panic());
    }

    #[tokio::test]
    async fn graceful_stop_finishes_outbox_publication_and_acknowledgement() {
        use rustok_outbox::{SysEventsMigration, entity};
        let db = Database::connect("sqlite::memory:").await.expect("sqlite");
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .expect("outbox schema");

        let tenant_id = Uuid::new_v4();
        let event = EventEnvelope::new(
            tenant_id,
            None,
            rustok_events::DomainEvent::TenantUpdated { tenant_id },
        );
        entity::Entity::insert(entity::ActiveModel {
            id: Set(event.id),
            tenant_id: Set(Some(tenant_id)),
            event_type: Set(event.event_type.clone()),
            schema_version: Set(i16::try_from(event.schema_version).expect("schema version fits")),
            payload: Set(serde_json::to_value(&event).expect("serialize event")),
            status: Set(entity::SysEventStatus::Pending),
            retry_count: Set(0),
            next_attempt_at: Set(None),
            last_error: Set(None),
            claimed_by: Set(None),
            claimed_at: Set(None),
            created_at: Set(chrono::Utc::now()),
            dispatched_at: Set(None),
        })
        .exec_without_returning(&db)
        .await
        .expect("queue one event");

        let (started_tx, started_rx) = oneshot::channel();
        let (complete_tx, complete_rx) = oneshot::channel();
        let transport = Arc::new(BlockingDelivery {
            started: Mutex::new(Some(started_tx)),
            complete: Mutex::new(Some(complete_rx)),
        });
        let relay = OutboxRelay::new(db.clone(), transport).with_config(RelayConfig {
            worker_id: "graceful-outbox-relay".to_string(),
            ..RelayConfig::default()
        });
        let (stop, stop_rx) = crate::services::stop_handle::StopHandle::new();
        let supervisor = spawn_outbox_relay_worker(
            RelayRuntimeConfig {
                interval: Duration::from_millis(5),
                relay,
            },
            stop_rx,
        );

        tokio::time::timeout(Duration::from_secs(2), started_rx)
            .await
            .expect("outbox dispatch began")
            .expect("publication started");
        stop.stop().await;
        assert!(
            !supervisor.is_finished(),
            "stop must not cancel the current publish before acknowledgement"
        );
        complete_tx.send(()).expect("permit publish completion");
        tokio::time::timeout(Duration::from_secs(2), supervisor)
            .await
            .expect("cooperative relay drain")
            .expect("relay supervisor joined");

        let acknowledged = entity::Entity::find_by_id(event.id)
            .one(&db)
            .await
            .expect("read outbox event")
            .expect("queued event retained");
        assert_eq!(acknowledged.status, entity::SysEventStatus::Dispatched);
    }
}

fn outbox_relay_worker_context() -> PortContext {
    PortContext::new(
        "platform",
        PortActor::service("rustok-server.outbox-relay-worker"),
        "und",
        format!("outbox-relay-worker:{}", uuid::Uuid::new_v4()),
    )
    .with_idempotency_key(format!("outbox-relay-tick:{}", uuid::Uuid::new_v4()))
    // One relay pass may dispatch a full batch; the deadline bounds the
    // whole pass, not a single event, so it must cover batch latency.
    .with_deadline(Duration::from_secs(600))
}

#[cfg(test)]
fn transport_with_local_delivery(
    primary: Arc<dyn EventTransport>,
    channel_capacity: usize,
) -> (Arc<dyn EventTransport>, EventBus) {
    transport_with_local_delivery_policy(primary, channel_capacity, false)
}

#[cfg(test)]
fn transport_with_local_delivery_policy(
    primary: Arc<dyn EventTransport>,
    channel_capacity: usize,
    checkpoint_enabled: bool,
) -> (Arc<dyn EventTransport>, EventBus) {
    transport_with_primary_delivery(
        FanoutPrimary::Test {
            transport: primary,
            checkpoint_enabled,
        },
        channel_capacity,
    )
}

#[cfg(test)]
fn transport_with_primary_delivery(
    primary: FanoutPrimary,
    channel_capacity: usize,
) -> (Arc<dyn EventTransport>, EventBus) {
    let local = MemoryTransport::with_capacity(channel_capacity);
    let listener_bus = local.event_bus();
    let transport = LocalDeliveryFanoutTransport { primary, local };
    (Arc::new(transport), listener_bus)
}

#[derive(Clone)]
struct LocalEventDeliveryTransport {
    local: MemoryTransport,
}

#[async_trait]
impl EventTransport for LocalEventDeliveryTransport {
    async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
        let event_id = envelope.id;
        let event_type = envelope.event.event_type();
        if let Err(error) = self
            .local
            .event_bus()
            .publish_root_envelope_and_wait(envelope)
            .await
        {
            EVENT_LOCAL_DELIVERY_FAILURE_TOTAL.fetch_add(1, Ordering::Relaxed);
            rustok_telemetry::metrics::record_event_error(event_type, "local_delivery");
            tracing::error!(
                event_id = %event_id,
                event_type,
                failure_code = "local_root_event_delivery_failed",
                "Local root-event delivery failed"
            );
            return Err(error);
        }
        Ok(())
    }

    async fn publish_contract(&self, envelope: ContractEventEnvelope) -> rustok_core::Result<()> {
        let event_id = envelope.id();
        let event_type = envelope.event_type().to_owned();
        if let Err(error) = self.local.publish_contract(envelope).await {
            EVENT_LOCAL_DELIVERY_FAILURE_TOTAL.fetch_add(1, Ordering::Relaxed);
            rustok_telemetry::metrics::record_event_error(&event_type, "local_contract_delivery");
            tracing::error!(
                %event_id,
                %event_type,
                failure_code = "local_contract_delivery_failed",
                "Local contract delivery failed"
            );
            return Err(error);
        }
        Ok(())
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::InMemory
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
#[derive(Clone)]
enum FanoutPrimary {
    Test {
        transport: Arc<dyn EventTransport>,
        checkpoint_enabled: bool,
    },
}

#[cfg(test)]
impl FanoutPrimary {
    fn transport(&self) -> &dyn EventTransport {
        match self {
            Self::Test { transport, .. } => transport.as_ref(),
        }
    }

    async fn publish_root(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
        match self {
            Self::Test {
                transport,
                checkpoint_enabled,
            } => {
                rustok_outbox::publish_primary_with_checkpoint(
                    envelope.id,
                    true,
                    *checkpoint_enabled,
                    transport.publish(envelope),
                )
                .await
            }
        }
    }

    async fn publish_contract(
        &self,
        envelope: ContractEventEnvelope,
        local_required: bool,
    ) -> rustok_core::Result<()> {
        match self {
            Self::Test {
                transport,
                checkpoint_enabled,
            } => {
                rustok_outbox::publish_primary_with_checkpoint(
                    envelope.id(),
                    local_required,
                    *checkpoint_enabled,
                    transport.publish_contract(envelope),
                )
                .await
            }
        }
    }
}

#[cfg(test)]
#[derive(Clone)]
struct LocalDeliveryFanoutTransport {
    primary: FanoutPrimary,
    local: MemoryTransport,
}

#[cfg(test)]
#[async_trait]
impl EventTransport for LocalDeliveryFanoutTransport {
    async fn publish(&self, envelope: EventEnvelope) -> rustok_core::Result<()> {
        // Refuse before remote publication if the local listener registry is unavailable.
        // A committed external-primary checkpoint survives local failure.
        // Without that evidence the original event identity can redeliver.
        let local_bus = self.local.event_bus();
        local_bus.ensure_local_listeners_running()?;
        self.primary.publish_root(envelope.clone()).await?;
        let event_id = envelope.id;
        let event_type = envelope.event.event_type();
        rustok_core::events::check_event_dispatch(&event_id.to_string()).await?;
        if let Err(error) = measure_outbox_iggy_stage(
            OutboxIggyStage::LocalDelivery,
            local_bus.publish_root_envelope_and_wait(envelope),
        )
        .await
        {
            EVENT_LOCAL_DELIVERY_FAILURE_TOTAL.fetch_add(1, Ordering::Relaxed);
            rustok_telemetry::metrics::record_event_error(event_type, "local_delivery");
            tracing::error!(
                event_id = %event_id,
                event_type,
                failure_code = "remote_accepted_local_root_delivery_failed",
                "Remote event was accepted but acknowledged local module delivery failed"
            );
            return Err(error);
        }
        Ok(())
    }

    async fn publish_contract(&self, envelope: ContractEventEnvelope) -> rustok_core::Result<()> {
        let payload = envelope
            .payload()
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        let local_bus = self.local.event_bus();
        // Validate the explicit registry before the irreversible primary publish,
        // including for root envelopes and remote-only sealed families.
        let has_local_handler = local_bus.has_contract_handler(&envelope)?;
        let deliver_locally = matches!(payload, ContractEventPayload::Root(_)) || has_local_handler;
        if payload.requires_module_delivery() && !deliver_locally {
            return Err(rustok_core::Error::External(
                "Required sealed module delivery is unavailable; retain the original outbox identity".to_owned(),
            ));
        }
        // Pin the local delivery obligation and retain confirmed primary
        // acceptance before attempting the process-local projection.
        self.primary
            .publish_contract(envelope.clone(), deliver_locally)
            .await?;
        if deliver_locally {
            let event_id = envelope.id();
            let event_type = envelope.event_type().to_owned();
            rustok_core::events::check_event_dispatch(&event_id.to_string()).await?;
            if let Err(error) = measure_outbox_iggy_stage(
                OutboxIggyStage::LocalDelivery,
                local_bus.publish_contract_envelope(envelope),
            )
            .await
            {
                EVENT_LOCAL_DELIVERY_FAILURE_TOTAL.fetch_add(1, Ordering::Relaxed);
                rustok_telemetry::metrics::record_event_error(
                    &event_type,
                    "local_contract_delivery",
                );
                tracing::error!(
                    %event_id, %event_type, code = "events.contract_local_delivery_failed",
                    "Local contract delivery failed; retain the same outbox identity for retry"
                );
                return Err(error);
            }
        }
        Ok(())
    }

    async fn acknowledge(&self, event_id: uuid::Uuid) -> rustok_core::Result<()> {
        self.primary.transport().acknowledge(event_id).await
    }

    // Transactional appends go to the primary only; local fanout is a
    // publish-time concern.
    fn supports_transactional_writes(&self) -> bool {
        self.primary.transport().supports_transactional_writes()
    }

    async fn write_root_in_transaction(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        envelope: EventEnvelope,
    ) -> rustok_core::Result<()> {
        self.primary
            .transport()
            .write_root_in_transaction(transaction, envelope)
            .await
    }

    async fn write_contract_in_transaction(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        envelope: ContractEventEnvelope,
    ) -> rustok_core::Result<()> {
        self.primary
            .transport()
            .write_contract_in_transaction(transaction, envelope)
            .await
    }

    async fn write_contract_once_in_transaction(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        envelope: ContractEventEnvelope,
    ) -> std::result::Result<uuid::Uuid, ContractEventWriteOnceError> {
        self.primary
            .transport()
            .write_contract_once_in_transaction(transaction, envelope)
            .await
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        self.primary.transport().reliability_level()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::event_bus::assert_root_delivery;
    use async_trait::async_trait;
    use rustok_core::events::{EventDispatcher, EventHandler, HandlerResult, RunningDispatcher};
    use rustok_events::{DomainEvent, EventEnvelope};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use uuid::Uuid;

    struct RootListener {
        handled: Arc<Mutex<Vec<EventEnvelope>>>,
        fail: Arc<AtomicBool>,
    }

    #[async_trait]
    impl EventHandler for RootListener {
        fn name(&self) -> &'static str {
            "root_local_delivery_regression"
        }

        fn handles(&self, event: &DomainEvent) -> bool {
            matches!(event, DomainEvent::TenantUpdated { .. })
        }

        async fn handle(&self, envelope: &EventEnvelope) -> HandlerResult {
            self.handled.lock().unwrap().push(envelope.clone());
            if self.fail.load(Ordering::SeqCst) {
                return Err(rustok_core::Error::External(
                    "root projection unavailable".to_owned(),
                ));
            }
            Ok(())
        }
    }

    fn listen_root(
        bus: EventBus,
        handled: Arc<Mutex<Vec<EventEnvelope>>>,
        fail: Arc<AtomicBool>,
    ) -> RunningDispatcher {
        let mut dispatcher = EventDispatcher::new(bus);
        dispatcher.register(RootListener { handled, fail });
        dispatcher.start_with_contract_delivery().unwrap()
    }

    #[tokio::test]
    async fn existing_event_runtime_is_reused_without_rereading_desired_policy() {
        // A disconnected DB proves that reuse does not query desired settings.
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let transport = shared_event_transport(&ctx);
        let published = Arc::new(EventRuntime {
            delivery_profile: EventDeliveryProfile::Outbox,
            iggy_mode: None,
            transport: transport.clone(),
            listener_bus: MemoryTransport::with_capacity(8).event_bus(),
            relay_config: None,
            outbox_retention: None,
            owner_receipt_retention: None,
            channel_capacity: 8,
            relay_fallback_active: false,
        });
        ctx.shared_insert(published.clone());

        let (first, second) = tokio::join!(build_event_runtime(&ctx), build_event_runtime(&ctx));
        for result in [first, second] {
            let runtime = result.expect("published event runtime must be reused");
            assert!(Arc::ptr_eq(&runtime.transport, &transport));
            assert_eq!(runtime.delivery_profile, EventDeliveryProfile::Outbox);
        }
        assert!(Arc::ptr_eq(
            &ctx.shared_get::<Arc<EventRuntime>>().unwrap(),
            &published,
        ));
        StopHandle::ensure(&ctx).stop().await;
        assert!(build_event_runtime(&ctx).await.is_err());
    }

    #[tokio::test]
    async fn event_runtime_publication_is_fenced_after_preparation_loses_to_stop() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let runtime = EventRuntime {
            delivery_profile: EventDeliveryProfile::Outbox,
            iggy_mode: None,
            transport: Arc::new(MemoryTransport::with_capacity(8)),
            listener_bus: MemoryTransport::with_capacity(8).event_bus(),
            relay_config: None,
            outbox_retention: None,
            owner_receipt_retention: None,
            channel_capacity: 8,
            relay_fallback_active: false,
        };
        let stop = StopHandle::ensure(&ctx);
        stop.stop().await;

        assert!(!publish_event_runtime(
            &ctx, &stop, &runtime, None, None, None
        ));
        assert!(!ctx.shared_contains::<Arc<EventRuntime>>());
    }

    #[tokio::test]
    async fn stopped_event_runtime_initialization_does_not_wait_for_busy_owner() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let initialization = EventRuntimeInitializationLock::ensure(&ctx);
        let _guard = initialization.lock().await;
        StopHandle::ensure(&ctx).stop().await;
        let result = tokio::time::timeout(Duration::from_secs(1), build_event_runtime(&ctx))
            .await
            .expect("stopped initializer must not wait for initialization lock");
        assert!(result.is_err());
        assert!(!ctx.shared_contains::<Arc<EventRuntime>>());
    }

    #[tokio::test]
    async fn failed_event_runtime_validation_does_not_leave_cache_workers_running() {
        let db = rustok_test_utils::setup_test_db().await;
        let mut settings = crate::common::settings::RustokSettings::default();
        settings.events.delivery_profile = crate::common::settings::EventDeliveryProfile::Outbox;
        settings.events.outbox_retention.enabled = true;
        settings.events.outbox_retention.retention_days = 0;
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(db, settings);
        crate::services::cache_runtime::ensure_cache_service(&ctx);

        let error = match build_event_runtime(&ctx).await {
            Err(error) => error,
            Ok(_) => panic!("invalid retention settings must fail event runtime bootstrap"),
        };
        assert!(error.to_string().contains("retention_days"));
        assert!(
            !ctx.shared_contains::<crate::services::tenant_cache_generation::TenantCacheGenerationListenerHandle>(),
            "tenant listener must not start before runtime validation succeeds"
        );
        assert!(
            !ctx.shared_contains::<crate::services::rbac_cache_invalidation::RbacCacheInvalidationListenerHandle>(),
            "RBAC listener must not start before runtime validation succeeds"
        );
        assert!(
            !ctx.shared_contains::<crate::services::cache_redis_status_monitor::CacheRedisStatusMonitorHandle>(),
            "Redis status monitor must not start before runtime validation succeeds"
        );
    }

    #[test]
    fn outbox_retention_batch_limit_matches_storage_contract() {
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let settings = crate::common::settings::OutboxRetentionSettings {
            enabled: true,
            retention_days: 30,
            batch_size: MAX_OUTBOX_RETENTION_BATCH_SIZE + 1,
            interval_seconds: 60,
            ..Default::default()
        };
        let error = match resolve_outbox_retention(&ctx, &settings) {
            Err(error) => error,
            Ok(_) => panic!("retention batch size must respect the storage bound"),
        };
        assert!(error.to_string().contains(&format!(
            "batch_size must be between 1 and {MAX_OUTBOX_RETENTION_BATCH_SIZE}"
        )));
    }

    #[test]
    fn outbox_retention_rejects_intervals_that_can_disable_pruning() {
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let settings = crate::common::settings::OutboxRetentionSettings {
            enabled: true,
            retention_days: 30,
            batch_size: 100,
            interval_seconds: MAX_OUTBOX_RETENTION_INTERVAL_SECONDS + 1,
            ..Default::default()
        };
        let error = match resolve_outbox_retention(&ctx, &settings) {
            Err(error) => error,
            Ok(_) => panic!("retention polling must remain bounded"),
        };
        assert!(
            error
                .to_string()
                .contains("interval_seconds must be between")
        );
    }

    #[tokio::test]
    async fn single_node_outbox_target_counts_local_root_projection_failures() {
        let local = MemoryTransport::with_capacity(8);
        let listener_bus = local.event_bus();
        let target = LocalEventDeliveryTransport { local };
        let handled = Arc::new(Mutex::new(vec![]));
        let running = listen_root(
            listener_bus,
            handled.clone(),
            Arc::new(AtomicBool::new(true)),
        );
        let envelope = EventEnvelope::new(
            Uuid::from_u128(11),
            None,
            DomainEvent::TenantUpdated {
                tenant_id: Uuid::from_u128(11),
            },
        );
        let failures_before = event_local_delivery_metrics_snapshot().failure_total;

        assert!(target.publish(envelope).await.is_err());
        assert_eq!(handled.lock().unwrap().len(), 1);
        assert!(
            event_local_delivery_metrics_snapshot().failure_total > failures_before,
            "single-node local delivery failures must be observable"
        );
        running.stop().await.expect("root dispatcher stop");
    }

    #[tokio::test]
    async fn single_node_outbox_target_waits_for_root_projection_completion() {
        let local = MemoryTransport::with_capacity(8);
        let listener_bus = local.event_bus();
        let target = LocalEventDeliveryTransport { local };
        let handled = Arc::new(Mutex::new(vec![]));
        let running = listen_root(
            listener_bus,
            handled.clone(),
            Arc::new(AtomicBool::new(false)),
        );
        let envelope = EventEnvelope::new(
            Uuid::from_u128(10),
            None,
            DomainEvent::TenantUpdated {
                tenant_id: Uuid::from_u128(10),
            },
        );

        target.publish(envelope.clone()).await.unwrap();
        assert_root_delivery(&handled.lock().unwrap(), &[&envelope]);
        running.stop().await.expect("root dispatcher stop");
    }

    #[tokio::test]
    async fn fanout_transport_waits_for_local_root_handler_after_primary_acceptance() {
        let primary = MemoryTransport::with_capacity(8);
        let mut primary_receiver = primary.subscribe();
        let (transport, listener_bus) = transport_with_local_delivery(Arc::new(primary), 8);
        let handled = Arc::new(Mutex::new(vec![]));
        let running = listen_root(
            listener_bus,
            handled.clone(),
            Arc::new(AtomicBool::new(false)),
        );
        let envelope = EventEnvelope::new(
            Uuid::from_u128(1),
            None,
            DomainEvent::TenantUpdated {
                tenant_id: Uuid::from_u128(1),
            },
        );

        transport.publish(envelope.clone()).await.unwrap();
        assert_eq!(primary_receiver.recv().await.unwrap().id, envelope.id);
        assert_root_delivery(&handled.lock().unwrap(), &[&envelope]);
        running.stop().await.expect("root dispatcher stop");
    }

    #[tokio::test]
    async fn fanout_transport_does_not_deliver_locally_when_primary_rejects() {
        let primary = MemoryTransport::with_capacity(8);
        let (transport, listener_bus) = transport_with_local_delivery(Arc::new(primary), 8);
        let handled = Arc::new(Mutex::new(vec![]));
        let running = listen_root(
            listener_bus,
            handled.clone(),
            Arc::new(AtomicBool::new(false)),
        );
        let envelope = EventEnvelope::new(
            Uuid::from_u128(2),
            None,
            DomainEvent::TenantUpdated {
                tenant_id: Uuid::from_u128(2),
            },
        );

        assert!(transport.publish(envelope).await.is_err());
        assert!(handled.lock().unwrap().is_empty());
        running.stop().await.expect("root dispatcher stop");
    }

    #[tokio::test]
    async fn missing_local_dispatcher_is_rejected_before_remote_publication() {
        let primary = MemoryTransport::with_capacity(8);
        let mut primary_receiver = primary.subscribe();
        let (transport, listener_bus) = transport_with_local_delivery(Arc::new(primary), 8);
        let envelope = EventEnvelope::new(
            Uuid::from_u128(3),
            None,
            DomainEvent::TenantUpdated {
                tenant_id: Uuid::from_u128(3),
            },
        );

        assert!(
            transport.publish(envelope.clone()).await.is_err(),
            "a missing local dispatcher must refuse before irreversible publication"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(10), primary_receiver.recv())
                .await
                .is_err(),
            "the primary must not receive an event without a bound local registry"
        );

        let running = EventDispatcher::new(listener_bus)
            .start_with_contract_delivery()
            .unwrap();
        transport.publish(envelope.clone()).await.unwrap();
        assert_eq!(primary_receiver.recv().await.unwrap().id, envelope.id);
        running.stop().await.expect("empty root dispatcher stop");
    }

    #[tokio::test]
    async fn durable_fanout_retries_local_projection_without_republishing_confirmed_primary() {
        use rustok_outbox::{OutboxTransport, SysEventsMigration, entity};
        use sea_orm::{Database, EntityTrait};
        use sea_orm_migration::{MigrationTrait, SchemaManager};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let primary = MemoryTransport::with_capacity(8);
        let mut primary_receiver = primary.subscribe();
        let primary: Arc<dyn EventTransport> = Arc::new(primary);
        let (transport, listener_bus) =
            transport_with_local_delivery_policy(primary.clone(), 8, true);
        let handled = Arc::new(Mutex::new(vec![]));
        let fail = Arc::new(AtomicBool::new(true));
        let running = listen_root(listener_bus, handled.clone(), fail);
        let tenant_id = Uuid::new_v4();
        let envelope =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        OutboxTransport::new(db.clone())
            .publish(envelope.clone())
            .await
            .unwrap();
        let config = RelayConfig {
            backoff_base: Duration::from_millis(1),
            backoff_max: Duration::from_millis(1),
            ..Default::default()
        };
        let relay = OutboxRelay::new(db.clone(), transport)
            .with_config(config.clone())
            .with_delivery_route("server-external-test");
        assert_eq!(relay.process_pending_once(None).await.unwrap(), 1);
        assert_eq!(primary_receiver.try_recv().unwrap().id, envelope.id);
        let pending = entity::Entity::find_by_id(envelope.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(pending.status, entity::SysEventStatus::Pending);
        assert_eq!(pending.retry_count, 1);
        running.stop().await.unwrap();
        drop(relay);
        // Respect the persisted retry deadline instead of bypassing the
        // guarded event-state graph by rewriting next_attempt_at.
        tokio::time::sleep(Duration::from_millis(10)).await;

        let (transport, listener_bus) = transport_with_local_delivery_policy(primary, 8, true);
        let running = listen_root(
            listener_bus,
            handled.clone(),
            Arc::new(AtomicBool::new(false)),
        );
        let restarted = OutboxRelay::new(db.clone(), transport)
            .with_config(config)
            .with_delivery_route("server-external-test");
        assert_eq!(restarted.process_pending_once(None).await.unwrap(), 1);
        let delivered = entity::Entity::find_by_id(envelope.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(delivered.status, entity::SysEventStatus::Dispatched);
        assert!(matches!(
            primary_receiver.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
        assert_root_delivery(&handled.lock().unwrap(), &[&envelope, &envelope]);
        running.stop().await.unwrap();
    }

    #[tokio::test]
    async fn local_root_projection_failure_is_returned_to_the_outbox_relay() {
        let primary = MemoryTransport::with_capacity(8);
        let mut primary_receiver = primary.subscribe();
        let (transport, listener_bus) = transport_with_local_delivery(Arc::new(primary), 8);
        let handled = Arc::new(Mutex::new(vec![]));
        let fail = Arc::new(AtomicBool::new(true));
        let running = listen_root(listener_bus, handled.clone(), fail.clone());
        let envelope = EventEnvelope::new(
            Uuid::from_u128(4),
            None,
            DomainEvent::TenantUpdated {
                tenant_id: Uuid::from_u128(4),
            },
        );

        assert!(transport.publish(envelope.clone()).await.is_err());
        assert_eq!(primary_receiver.recv().await.unwrap().id, envelope.id);
        assert_eq!(handled.lock().unwrap().len(), 1);

        fail.store(false, Ordering::SeqCst);
        transport.publish(envelope.clone()).await.unwrap();
        assert_eq!(primary_receiver.recv().await.unwrap().id, envelope.id);
        assert_root_delivery(&handled.lock().unwrap(), &[&envelope, &envelope]);
        running.stop().await.expect("root dispatcher stop");
    }
}

#[cfg(test)]
mod contract_delivery_tests {
    use super::*;
    use rustok_core::events::{EventDispatcher, EventHandler, HandlerResult, RunningDispatcher};
    use rustok_events::{
        DomainEvent, InventoryReservationEvent, InventorySourceEvent, ProductIndexRefreshEvent,
    };
    use std::sync::{Mutex, atomic::AtomicBool};
    use uuid::Uuid;

    /// A transport contract double, not evidence of a running Iggy broker/cursor.
    struct Primary {
        accepted: Arc<Mutex<Vec<ContractEventEnvelope>>>,
        fail: Arc<AtomicBool>,
    }

    #[async_trait]
    impl EventTransport for Primary {
        async fn publish(&self, _envelope: EventEnvelope) -> rustok_core::Result<()> {
            Err(rustok_core::Error::Validation(
                "no root fallback in this sealed regression".to_owned(),
            ))
        }
        async fn publish_contract(
            &self,
            envelope: ContractEventEnvelope,
        ) -> rustok_core::Result<()> {
            if self.fail.load(Ordering::SeqCst) {
                return Err(rustok_core::Error::External(
                    "primary unavailable".to_owned(),
                ));
            }
            self.accepted.lock().unwrap().push(envelope);
            Ok(())
        }
        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::Streaming
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    struct Listener {
        handled: Arc<Mutex<Vec<ContractEventEnvelope>>>,
        fail: Arc<AtomicBool>,
    }

    #[async_trait]
    impl EventHandler for Listener {
        fn name(&self) -> &'static str {
            "sealed_local_delivery_regression"
        }
        fn handles(&self, _event: &DomainEvent) -> bool {
            false
        }
        async fn handle(&self, _envelope: &EventEnvelope) -> HandlerResult {
            Err(rustok_core::Error::Validation(
                "sealed facts are not root events".to_owned(),
            ))
        }
        fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
            matches!(payload, ContractEventPayload::InventoryReservation(_))
        }
        async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> HandlerResult {
            self.handled.lock().unwrap().push(envelope.clone());
            if self.fail.load(Ordering::SeqCst) {
                return Err(rustok_core::Error::External(
                    "projection unavailable".to_owned(),
                ));
            }
            Ok(())
        }
    }

    fn envelope() -> ContractEventEnvelope {
        ContractEventEnvelope::new(
            Uuid::new_v4(),
            Some(Uuid::new_v4()),
            InventoryReservationEvent::Changed {
                product_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
            },
        )
        .unwrap()
    }

    fn listen(
        bus: EventBus,
        handled: Arc<Mutex<Vec<ContractEventEnvelope>>>,
        fail: Arc<AtomicBool>,
    ) -> RunningDispatcher {
        let mut dispatcher = EventDispatcher::new(bus);
        dispatcher.register(Listener { handled, fail });
        dispatcher.start_with_contract_delivery().unwrap()
    }

    #[tokio::test]
    async fn outbox_memory_target_delivers_the_exact_sealed_envelope_to_its_listener_bus() {
        let target = MemoryTransport::with_capacity(8);
        let handled = Arc::new(Mutex::new(vec![]));
        let running = listen(
            target.event_bus(),
            handled.clone(),
            Arc::new(AtomicBool::new(false)),
        );
        let envelope = envelope();
        target.publish_contract(envelope.clone()).await.unwrap();
        assert_eq!(*handled.lock().unwrap(), vec![envelope]);
        running.stop().await.expect("dispatcher stop");
    }

    #[tokio::test]
    async fn primary_refusal_precedes_local_sealed_delivery() {
        let accepted = Arc::new(Mutex::new(vec![]));
        let handled = Arc::new(Mutex::new(vec![]));
        let (target, bus) = transport_with_local_delivery(
            Arc::new(Primary {
                accepted: accepted.clone(),
                fail: Arc::new(AtomicBool::new(true)),
            }),
            8,
        );
        let running = listen(bus, handled.clone(), Arc::new(AtomicBool::new(false)));
        assert!(target.publish_contract(envelope()).await.is_err());
        assert!(accepted.lock().unwrap().is_empty());
        assert!(handled.lock().unwrap().is_empty());
        running.stop().await.expect("dispatcher stop");
    }

    #[tokio::test]
    async fn local_failure_retains_original_frame_for_at_least_once_primary_and_local_retry() {
        let accepted = Arc::new(Mutex::new(vec![]));
        let handled = Arc::new(Mutex::new(vec![]));
        let fail_local = Arc::new(AtomicBool::new(true));
        let (target, bus) = transport_with_local_delivery(
            Arc::new(Primary {
                accepted: accepted.clone(),
                fail: Arc::new(AtomicBool::new(false)),
            }),
            8,
        );
        let mut root = bus.subscribe();
        let running = listen(bus, handled.clone(), fail_local.clone());
        let envelope = envelope();
        assert!(target.publish_contract(envelope.clone()).await.is_err());
        fail_local.store(false, Ordering::SeqCst);
        target.publish_contract(envelope.clone()).await.unwrap();
        assert_eq!(
            *accepted.lock().unwrap(),
            vec![envelope.clone(), envelope.clone()]
        );
        assert_eq!(*handled.lock().unwrap(), vec![envelope.clone(), envelope]);
        assert!(root.try_recv().is_err());
        running.stop().await.expect("dispatcher stop");
    }

    #[tokio::test]
    async fn unregistered_or_stopped_listener_registry_cannot_silently_skip_inventory() {
        let accepted = Arc::new(Mutex::new(vec![]));
        let (target, bus) = transport_with_local_delivery(
            Arc::new(Primary {
                accepted: accepted.clone(),
                fail: Arc::new(AtomicBool::new(false)),
            }),
            8,
        );
        assert!(target.publish_contract(envelope()).await.is_err());
        let running = listen(
            bus,
            Arc::new(Mutex::new(vec![])),
            Arc::new(AtomicBool::new(false)),
        );
        running.abort();
        assert!(target.publish_contract(envelope()).await.is_err());
        assert!(accepted.lock().unwrap().is_empty());
    }

    struct SourceListener(Listener);
    #[async_trait]
    impl EventHandler for SourceListener {
        fn name(&self) -> &'static str {
            "inventory_source_delivery_regression"
        }
        fn handles(&self, _event: &DomainEvent) -> bool {
            false
        }
        async fn handle(&self, _envelope: &EventEnvelope) -> HandlerResult {
            Err(rustok_core::Error::Validation(
                "source facts have no root fallback".into(),
            ))
        }
        fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
            matches!(payload, ContractEventPayload::InventorySource(_))
        }
        async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> HandlerResult {
            self.0.handle_contract(envelope).await
        }
    }
    fn source_envelope(activation: bool) -> ContractEventEnvelope {
        let baseline_id = Uuid::new_v4();
        let event = if activation {
            InventorySourceEvent::BaselineActivated { baseline_id }
        } else {
            InventorySourceEvent::Changed {
                baseline_id,
                variant_id: Uuid::new_v4(),
                source_version: 2,
            }
        };
        let id = if activation {
            baseline_id
        } else {
            Uuid::new_v4()
        };
        ContractEventEnvelope::new_with_envelope_id(id, Uuid::new_v4(), Some(Uuid::new_v4()), event)
            .unwrap()
    }
    fn listen_source(
        bus: EventBus,
        handled: Arc<Mutex<Vec<ContractEventEnvelope>>>,
        fail: Arc<AtomicBool>,
    ) -> RunningDispatcher {
        let mut dispatcher = EventDispatcher::new(bus);
        dispatcher.register(SourceListener(Listener { handled, fail }));
        dispatcher.start_with_contract_delivery().unwrap()
    }

    #[tokio::test]
    async fn active_unmatched_registry_refuses_required_inventory_families_before_primary_acceptance()
     {
        let accepted = Arc::new(Mutex::new(vec![]));
        let (target, bus) = transport_with_local_delivery(
            Arc::new(Primary {
                accepted: accepted.clone(),
                fail: Arc::new(AtomicBool::new(false)),
            }),
            8,
        );
        let running = EventDispatcher::new(bus)
            .start_with_contract_delivery()
            .unwrap();
        for frame in [envelope(), source_envelope(false), source_envelope(true)] {
            assert!(target.publish_contract(frame).await.is_err());
        }
        assert!(accepted.lock().unwrap().is_empty());
        running.stop().await.expect("dispatcher stop");
    }

    #[tokio::test]
    async fn source_family_cannot_be_acknowledged_by_a_running_reservation_only_listener() {
        let accepted = Arc::new(Mutex::new(vec![]));
        let handled = Arc::new(Mutex::new(vec![]));
        let (target, bus) = transport_with_local_delivery(
            Arc::new(Primary {
                accepted: accepted.clone(),
                fail: Arc::new(AtomicBool::new(false)),
            }),
            8,
        );
        let running = listen(bus, handled.clone(), Arc::new(AtomicBool::new(false)));
        assert!(
            target
                .publish_contract(source_envelope(false))
                .await
                .is_err()
        );
        assert!(
            target
                .publish_contract(source_envelope(true))
                .await
                .is_err()
        );
        assert!(accepted.lock().unwrap().is_empty());
        assert!(handled.lock().unwrap().is_empty());
        running.stop().await.expect("dispatcher stop");
    }

    #[tokio::test]
    async fn source_memory_profile_awaits_exact_registered_facts_and_refuses_after_shutdown() {
        let target = MemoryTransport::with_capacity(8);
        let handled = Arc::new(Mutex::new(vec![]));
        let running = listen_source(
            target.event_bus(),
            handled.clone(),
            Arc::new(AtomicBool::new(false)),
        );
        let frames = [source_envelope(false), source_envelope(true)];
        for frame in &frames {
            target.publish_contract(frame.clone()).await.unwrap();
        }
        assert_eq!(*handled.lock().unwrap(), frames.to_vec());
        running.stop().await.expect("dispatcher stop");
        assert!(target.publish_contract(frames[0].clone()).await.is_err());
    }

    #[tokio::test]
    async fn source_fanout_listener_error_retains_the_same_frame_for_at_least_once_retry() {
        let accepted = Arc::new(Mutex::new(vec![]));
        let handled = Arc::new(Mutex::new(vec![]));
        let failing = Arc::new(AtomicBool::new(true));
        let (target, bus) = transport_with_local_delivery(
            Arc::new(Primary {
                accepted: accepted.clone(),
                fail: Arc::new(AtomicBool::new(false)),
            }),
            8,
        );
        let running = listen_source(bus, handled.clone(), failing.clone());
        let frame = source_envelope(false);
        assert!(target.publish_contract(frame.clone()).await.is_err());
        failing.store(false, Ordering::SeqCst);
        target.publish_contract(frame.clone()).await.unwrap();
        assert_eq!(
            *accepted.lock().unwrap(),
            vec![frame.clone(), frame.clone()]
        );
        assert_eq!(*handled.lock().unwrap(), vec![frame.clone(), frame]);
        running.stop().await.expect("dispatcher stop");
    }

    #[tokio::test]
    async fn remote_only_family_uses_primary_with_an_explicitly_empty_listener_registry() {
        let accepted = Arc::new(Mutex::new(vec![]));
        let (target, bus) = transport_with_local_delivery(
            Arc::new(Primary {
                accepted: accepted.clone(),
                fail: Arc::new(AtomicBool::new(false)),
            }),
            8,
        );
        let running = EventDispatcher::new(bus)
            .start_with_contract_delivery()
            .unwrap();
        let envelope = ContractEventEnvelope::new(
            Uuid::new_v4(),
            None,
            ProductIndexRefreshEvent::VariantRefreshRequested {
                product_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
                source_version: 1,
            },
        )
        .unwrap();

        target.publish_contract(envelope.clone()).await.unwrap();

        assert_eq!(*accepted.lock().unwrap(), vec![envelope]);
        running
            .stop()
            .await
            .expect("empty listener dispatcher stop");
    }

    #[tokio::test]
    async fn remote_only_family_uses_primary_without_being_reinterpreted_by_inventory_listener() {
        let accepted = Arc::new(Mutex::new(vec![]));
        let handled = Arc::new(Mutex::new(vec![]));
        let (target, bus) = transport_with_local_delivery(
            Arc::new(Primary {
                accepted: accepted.clone(),
                fail: Arc::new(AtomicBool::new(false)),
            }),
            8,
        );
        let running = listen(bus, handled.clone(), Arc::new(AtomicBool::new(false)));
        // This is only a transport-double frame, not a Product owner publication or ledger proof.
        let envelope = ContractEventEnvelope::new(
            Uuid::new_v4(),
            None,
            ProductIndexRefreshEvent::VariantRefreshRequested {
                product_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
                source_version: 1,
            },
        )
        .unwrap();
        target.publish_contract(envelope.clone()).await.unwrap();
        assert_eq!(*accepted.lock().unwrap(), vec![envelope]);
        assert!(handled.lock().unwrap().is_empty());
        running.stop().await.expect("dispatcher stop");
    }
}
