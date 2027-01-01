#[cfg(test)]
use std::any::Any;
use std::sync::Arc;
use std::time::Duration;

use crate::error::{Error, Result};
#[cfg(test)]
use async_trait::async_trait;
use rustok_cache::CacheService;
use rustok_core::events::EventTransport;
#[cfg(test)]
use rustok_core::events::MemoryTransport;
use rustok_core::events::TransactionalEventBus;
#[cfg(test)]
use rustok_core::events::{ContractEventWriteOnceError, EventBus, EventEnvelope, ReliabilityLevel};
#[cfg(test)]
use rustok_events::ContractEventEnvelope;
#[cfg(test)]
use rustok_events::ContractEventPayload;
#[cfg(test)]
use rustok_events_module::LocalEventDeliveryTransport;
pub use rustok_events_module::outbox_relay_worker::{
    OutboxRelaySupervisorMetricsSnapshot, RelayRuntimeConfig,
    outbox_relay_supervisor_metrics_snapshot, spawn_outbox_relay_worker,
};
use rustok_events_module::{
    DeliveryEffectContext, DeliveryEffects, EventModuleSelection, PreparedEventGraph,
    RuntimePreparation, RuntimePreparationError,
};
pub use rustok_events_module::{
    EventLocalDeliveryMetricsSnapshot, event_local_delivery_metrics_snapshot,
};
use rustok_modules::{
    ArtifactEventDeliveryConfig, ArtifactEventProjectionTransport, ControlPlaneInfrastructure,
    ModuleControlPlane, SeaOrmArtifactEventSubscriptionProjector,
};
#[cfg(test)]
use rustok_outbox::OutboxRelay;
use rustok_outbox_ports::RelayAdmissionBinding;
#[cfg(test)]
use rustok_outbox_ports::RelayConfig;
#[cfg(test)]
use rustok_telemetry::metrics::{OutboxIggyStage, measure_outbox_iggy_stage};

#[cfg(test)]
use crate::common::settings::EventDeliveryProfile;
use crate::common::settings::RustokSettings;
use crate::services::app_lifecycle::DirectWorkerRegistrationLock;
use crate::services::event_delivery_settings_service::EventDeliverySettingsService;
use crate::services::rbac_cache_invalidation::start_rbac_cache_invalidation_listener;
use crate::services::server_runtime_context::{ServerRuntimeContext, ServerRuntimeContextLink};
use crate::services::stop_handle::{StopHandle, await_worker_startup_or_stop};
use crate::services::tenant_cache_generation::{
    TenantCacheGenerationTransport, start_tenant_cache_generation_listener,
};
use crate::services::tenant_generation_delivery_gate::TenantGenerationDeliveryGate;

/// Return the manifest selection captured during validated composition, never
/// infer module installation from a compiled crate, config file or database.
pub(crate) fn event_module_selection(ctx: &ServerRuntimeContext) -> EventModuleSelection {
    ctx.shared_get::<EventModuleSelection>().unwrap_or_default()
}

/// Resources installed only after the shared host startup fence, or rolled
/// back if startup fails before publication.
#[async_trait::async_trait]
trait EventStartupRegistration: Send + Sync {
    fn publish(self: Box<Self>, ctx: &ServerRuntimeContext);
    async fn abort(&self) -> rustok_core::Result<()>;
}

#[async_trait::async_trait]
impl EventStartupRegistration for PreparedEventGraph {
    fn publish(self: Box<Self>, ctx: &ServerRuntimeContext) {
        for resource in self.resources {
            ctx.shared_insert_event_resource(resource);
        }
    }

    async fn abort(&self) -> rustok_core::Result<()> {
        PreparedEventGraph::abort(self).await
    }
}

fn map_preparation_error(ctx: &ServerRuntimeContext, error: RuntimePreparationError) -> Error {
    if let Some(failure) = error.cleanup_failure() {
        record_startup_cleanup_failure(ctx, failure);
    }
    match error {
        RuntimePreparationError::Stopped => event_runtime_shutdown_error(),
        RuntimePreparationError::Core(error) => error.into(),
        other => Error::BadRequest(other.to_string()),
    }
}

/// Compensating cleanup is part of the host's shutdown evidence, not just a
/// diagnostic log. Preserve the original startup error while closing
/// admission if the resources cannot be proven released.
async fn settle_startup_cleanup(
    ctx: &ServerRuntimeContext,
    cleanup: impl std::future::Future<Output = rustok_core::Result<()>>,
    grace: Duration,
) {
    let failure = match tokio::time::timeout(grace, cleanup).await {
        Ok(Ok(())) => return,
        Ok(Err(_)) => "event_startup_cleanup_failed",
        Err(_) => "event_startup_cleanup_timeout",
    };
    record_startup_cleanup_failure(ctx, failure);
}

fn record_startup_cleanup_failure(ctx: &ServerRuntimeContext, failure: &'static str) {
    crate::services::app_lifecycle::record_runtime_shutdown_failure(
        ctx,
        "event startup resource cleanup",
    );
    StopHandle::ensure(ctx).request_stop();
    tracing::warn!(
        failure_code = failure,
        "Event startup resource cleanup incomplete"
    );
}

async fn abort_registration(
    ctx: &ServerRuntimeContext,
    registration: Option<&dyn EventStartupRegistration>,
) {
    if let Some(registration) = registration {
        settle_startup_cleanup(ctx, registration.abort(), Duration::from_secs(5)).await;
    }
}

pub use rustok_events_module::EventRuntime;

/// Resolved retention configuration: absent when retention is disabled, so the
/// readiness layer can distinguish "worker not required" from "worker stopped".
pub type OutboxRetentionRuntimeConfig =
    crate::services::outbox_retention_worker::OutboxRetentionRuntimeConfig;

pub(crate) type EventInitializationTask = tokio::task::JoinHandle<Result<EventRuntime>>;

/// Serialize initialization of the complete delivery graph per host and
/// retain the preparation task independently of its calling bootstrap future.
#[derive(Clone, Default)]
pub(crate) struct EventRuntimeInitializationLock(
    Arc<tokio::sync::Mutex<Option<EventInitializationTask>>>,
);

impl EventRuntimeInitializationLock {
    pub(crate) fn ensure(ctx: &ServerRuntimeContext) -> Self {
        ctx.shared_get_or_insert_with(Self::default)
    }

    pub(crate) async fn lock(
        &self,
    ) -> tokio::sync::MutexGuard<'_, Option<EventInitializationTask>> {
        self.0.lock().await
    }

    /// Admission has already been closed. A timed-out waiter leaves the
    /// task owned by the runtime rather than aborting connector setup or
    /// a compensating close. The host records an incomplete shutdown.
    pub(crate) async fn settle_for_shutdown(&self, deadline: tokio::time::Instant) -> bool {
        let Ok(mut slot) = tokio::time::timeout_at(deadline, self.lock()).await else {
            return false;
        };
        let Some(task) = slot.as_mut() else {
            return true;
        };
        match tokio::time::timeout_at(deadline, task).await {
            Ok(result) => {
                slot.take();
                if let Err(error) = result {
                    tracing::error!(?error, "Event runtime preparation task failed to join");
                    return false;
                }
                // An ordinary startup rejection is not a shutdown failure.
                true
            }
            Err(_) => false,
        }
    }
}

fn event_runtime_shutdown_error() -> Error {
    Error::Message("server shutdown started during event runtime initialization".to_string())
}

/// Select the actual DLQ owner only alongside an admitted SQL writer.
pub(crate) fn select_outbox_dlq(ctx: &ServerRuntimeContext, active: bool) {
    type Selected = rustok_outbox_ports::SharedOutboxDlqPort<sea_orm::DatabaseTransaction>;
    if active {
        let selected: Selected = Arc::new(rustok_outbox::dlq::NativeOutboxDlq::new(ctx.db_clone()));
        ctx.shared_insert(selected);
    } else {
        ctx.shared_remove::<Selected>();
    }
}

pub(crate) fn outbox_relay_admission(
    settings: &RustokSettings,
) -> RelayAdmissionBinding<sea_orm::DatabaseTransaction> {
    let events = &settings.events;
    RelayAdmissionBinding::new(
        rustok_events_module::resolve_outbox_relay_config(
            events.relay_batch_size,
            events.relay_max_concurrency,
            events.relay_claim_ttl_ms,
            &events.relay_retry_policy,
            &events.dlq,
        ),
        Some(Arc::new(rustok_outbox::OutboxRelayAdmission)),
    )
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
    Ok(rustok_events_module::registry_database_transport(
        ctx.db(),
        desired,
        &event_module_selection(ctx),
    )
    .await?)
}

pub async fn build_event_runtime(ctx: &ServerRuntimeContext) -> Result<EventRuntime> {
    let stop = StopHandle::ensure(ctx);
    let initialization = EventRuntimeInitializationLock::ensure(ctx);
    let mut slot = await_worker_startup_or_stop(&stop, initialization.lock())
        .await
        .ok_or_else(event_runtime_shutdown_error)?;

    // A cancelled waiter leaves the admitted task here. Join that exact task
    // before considering a new attempt, even if it has already published.
    if slot.is_none() {
        // Desired policy applies only after a controlled restart.
        if let Some(runtime) = ctx.shared_get::<Arc<EventRuntime>>() {
            return Ok((*runtime).clone());
        }
        let ctx = ctx.clone();
        let stop = stop.clone();
        *slot = Some(tokio::spawn(async move {
            prepare_event_runtime(&ctx, &stop).await
        }));
    }

    let result = slot
        .as_mut()
        .expect("event preparation task registered")
        .await;
    slot.take();
    match result {
        Ok(result) => result,
        Err(error) => {
            crate::services::app_lifecycle::record_runtime_shutdown_failure(
                ctx,
                "event runtime preparation task",
            );
            stop.request_stop();
            Err(Error::Message(format!(
                "event runtime preparation task failed: {error}"
            )))
        }
    }
}

async fn prepare_event_runtime(
    ctx: &ServerRuntimeContext,
    stop: &StopHandle,
) -> Result<EventRuntime> {
    if stop.is_stopping() {
        return Err(event_runtime_shutdown_error());
    }
    let settings = ctx.settings();
    let delivery_profile =
        await_worker_startup_or_stop(stop, EventDeliverySettingsService::desired_profile(ctx))
            .await
            .ok_or_else(event_runtime_shutdown_error)?
            .map_err(|error| Error::BadRequest(error.to_string()))?;
    let selection = event_module_selection(ctx);
    selection
        .require_profile(delivery_profile)
        .map_err(|error| Error::BadRequest(error.to_string()))?;
    let cache = ctx.shared_get::<CacheService>().ok_or_else(|| {
        Error::BadRequest("CacheService must be initialized before the event runtime".to_string())
    })?;

    // Events prepares the route and every worker configuration. The host
    // provides only its effect decorator and owner-admitted subscriptions;
    // publication and compensation remain fenced by the host lifecycle.
    let prepared = rustok_events_module::prepare_event_graph(
        RuntimePreparation {
            db: ctx.db(),
            profile: delivery_profile,
            selection: &selection,
            channel_capacity: settings.events.channel_capacity,
            background_workers: settings.runtime.runs_background_workers(),
            relay_interval: Duration::from_millis(settings.events.relay_interval_ms),
            relay_admission: outbox_relay_admission(settings),
            outbox_factory: Some(Arc::new(rustok_outbox::NativeOutboxRuntimeFactory)),
            historical_factory: Some(Arc::new(rustok_outbox::NativeOutboxHistoricalFactory)),
            retention: &settings.events.outbox_retention,
            connector: crate::services::iggy_connector_settings_service::context(ctx),
            journal: settings.events.iggy_journal.as_ref(),
        },
        &stop.subscribe(),
        |requirements| prepare_delivery_effects(ctx, &cache, requirements),
        |journal| {
            crate::services::event_delivery_settings_service::required_event_consumer_groups(
                ctx, journal, true,
            )
            .map_err(|error| RuntimePreparationError::Configuration(error.to_string()))
        },
    )
    .await
    .map_err(|error| map_preparation_error(ctx, error))?;
    let runtime = prepared.runtime.clone();
    let mut registration: Option<Box<dyn EventStartupRegistration>> = Some(Box::new(prepared));

    if stop.is_stopping() {
        abort_registration(ctx, registration.as_deref()).await;
        return Err(event_runtime_shutdown_error());
    }

    // All fallible transport/projector/configuration work has completed. Start the
    // generation listeners before returning the runtime, so no relay can publish into
    // an unobserved cache-generation channel.
    if let Err(error) = start_tenant_cache_generation_listener(ctx, cache.clone()).await {
        abort_registration(ctx, registration.as_deref()).await;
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
        abort_registration(ctx, registration.as_deref()).await;
        return Err(error);
    }
    crate::services::cache_redis_status_monitor::start_cache_status_monitor(ctx, cache.clone())
        .await;

    if !publish_event_runtime(ctx, stop, &runtime, &mut registration) {
        abort_registration(ctx, registration.as_deref()).await;
        return Err(event_runtime_shutdown_error());
    }
    Ok(runtime)
}

fn publish_event_runtime(
    ctx: &ServerRuntimeContext,
    stop: &StopHandle,
    runtime: &EventRuntime,
    registration: &mut Option<Box<dyn EventStartupRegistration>>,
) -> bool {
    // The async initialization barrier is bounded during shutdown. Use the
    // same synchronous gate as the shutdown take for final publication, even
    // if that barrier expired. Never hold it during I/O or connector cleanup.
    let publication_gate = DirectWorkerRegistrationLock::ensure(ctx);
    let _guard = publication_gate
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if stop.is_stopping() {
        return false;
    }
    if let Some(registration) = registration.take() {
        registration.publish(ctx);
    }
    // Publish the graph last so its consumers also see its prerequisites.
    ctx.shared_insert(Arc::new(runtime.clone()));
    true
}

fn prepare_delivery_effects(
    ctx: &ServerRuntimeContext,
    cache: &CacheService,
    requirements: DeliveryEffectContext,
) -> std::result::Result<DeliveryEffects, RuntimePreparationError> {
    #[cfg(feature = "mod-notifications")]
    let intake = requirements.independent_consumer_intake
        && crate::services::notification_outbox_intake_worker::outbox_intake_enabled_from_environment();
    #[cfg(feature = "mod-notifications")]
    if intake {
        ctx.require_worker_owner("notifications", "Notification event intake")
            .map_err(|error| RuntimePreparationError::Configuration(error.to_string()))?;
    }
    let control = match requirements.transactional_writer {
        Some(transport) => {
            let writer = TransactionalEventBus::new(transport);
            let infrastructure = ControlPlaneInfrastructure::default()
                .with_transactional_event_writer(Arc::new(writer));
            ModuleControlPlane::with_infrastructure(ctx.db_clone(), infrastructure)
        }
        None => ModuleControlPlane::new(ctx.db_clone()),
    };
    let projector = control
        .artifact_event_projector(ArtifactEventDeliveryConfig::default())
        .map_err(|error| {
            RuntimePreparationError::Configuration(format!(
                "Failed to initialize durable artifact event projection: {error}"
            ))
        })?;
    let runtime = ServerRuntimeContextLink::attached(ctx);
    let cache = cache.clone();
    let historical_local_drain = requirements.historical_local_drain;
    #[cfg(feature = "mod-notifications")]
    let db = ctx.db_clone();
    Ok(Arc::new(move |downstream| {
        let downstream = with_delivery_effects(
            runtime.clone(),
            &cache,
            projector.clone(),
            downstream,
            historical_local_drain,
        );
        #[cfg(feature = "mod-notifications")]
        if intake {
            return crate::services::notification_outbox_intake_worker::with_notification_event_intake(
                db.clone(), downstream,
            );
        }
        downstream
    }))
}

fn with_delivery_effects(
    runtime: ServerRuntimeContextLink,
    cache: &CacheService,
    projector: SeaOrmArtifactEventSubscriptionProjector,
    downstream: Arc<dyn EventTransport>,
    _historical_local_drain: bool,
) -> Arc<dyn EventTransport> {
    // Keep cache fencing and artifact projection on the side whose acknowledgement
    // represents completed local delivery. Root and sealed events use the same chain.
    let projected = Arc::new(ArtifactEventProjectionTransport::new(projector, downstream));
    let gate = TenantGenerationDeliveryGate::with_runtime_link(projected, runtime, cache.clone());
    #[cfg(feature = "mod-pages")]
    let gate = if _historical_local_drain {
        gate.with_pages_drain()
    } else {
        gate
    };
    Arc::new(TenantCacheGenerationTransport::new(
        Arc::new(gate),
        cache.clone(),
    ))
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
        rustok_core::events::check_event_dispatch(&envelope.id.to_string()).await?;
        measure_outbox_iggy_stage(
            OutboxIggyStage::LocalDelivery,
            LocalEventDeliveryTransport::new(local_bus).publish(envelope),
        )
        .await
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
            rustok_core::events::check_event_dispatch(&envelope.id().to_string()).await?;
            measure_outbox_iggy_stage(
                OutboxIggyStage::LocalDelivery,
                LocalEventDeliveryTransport::new(local_bus).publish_contract(envelope),
            )
            .await?;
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
        let transport: Arc<dyn EventTransport> =
            Arc::new(rustok_outbox::OutboxTransport::new(ctx.db_clone()));
        let published = Arc::new(EventRuntime {
            delivery_profile: EventDeliveryProfile::Outbox,
            iggy_mode: None,
            iggy_consumer_runtime: None,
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
            iggy_consumer_runtime: None,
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

        struct Pending(std::sync::Arc<std::sync::atomic::AtomicBool>);
        #[async_trait::async_trait]
        impl EventStartupRegistration for Pending {
            fn publish(self: Box<Self>, _ctx: &ServerRuntimeContext) {
                panic!("stopped startup published an optional transport");
            }

            async fn abort(&self) -> rustok_core::Result<()> {
                self.0.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            }
        }
        let aborted = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut registration: Option<Box<dyn EventStartupRegistration>> =
            Some(Box::new(Pending(aborted.clone())));
        assert!(!publish_event_runtime(
            &ctx,
            &stop,
            &runtime,
            &mut registration
        ));
        assert!(
            registration.is_some(),
            "refused publication must leave rollback authority intact"
        );
        abort_registration(&ctx, registration.as_deref()).await;
        assert!(aborted.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!ctx.shared_contains::<Arc<EventRuntime>>());
    }

    #[tokio::test]
    async fn prepared_owner_resources_are_registered_before_graph_publication() {
        #[derive(Clone, Debug, PartialEq, Eq)]
        struct ExampleOwnerResource(u64);
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let runtime = EventRuntime {
            delivery_profile: EventDeliveryProfile::Outbox,
            iggy_mode: None,
            iggy_consumer_runtime: None,
            transport: Arc::new(MemoryTransport::with_capacity(8)),
            listener_bus: MemoryTransport::with_capacity(8).event_bus(),
            relay_config: None,
            outbox_retention: None,
            owner_receipt_retention: None,
            channel_capacity: 8,
            relay_fallback_active: false,
        };
        let prepared = PreparedEventGraph {
            runtime: runtime.clone(),
            resources: vec![Arc::new(ExampleOwnerResource(42))],
        };
        let mut registration: Option<Box<dyn EventStartupRegistration>> = Some(Box::new(prepared));
        let stop = StopHandle::ensure(&ctx);
        assert!(publish_event_runtime(
            &ctx,
            &stop,
            &runtime,
            &mut registration
        ));
        assert!(registration.is_none());
        assert!(ctx.shared_contains::<Arc<EventRuntime>>());
        assert_eq!(
            ctx.shared_take::<ExampleOwnerResource>(),
            Some(ExampleOwnerResource(42))
        );
    }

    #[tokio::test]
    async fn successful_startup_cleanup_does_not_close_admission() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        settle_startup_cleanup(&ctx, async { Ok(()) }, Duration::from_secs(1)).await;
        assert!(!StopHandle::ensure(&ctx).is_stopping());
        crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn failed_or_timed_out_startup_cleanup_remains_visible_to_shutdown() {
        for timed_out in [false, true] {
            let ctx = ServerRuntimeContext::new(
                sea_orm::DatabaseConnection::default(),
                RustokSettings::default(),
            );
            settle_startup_cleanup(
                &ctx,
                async {
                    if timed_out {
                        std::future::pending::<()>().await;
                    }
                    Err(rustok_core::Error::External("cleanup refused".into()))
                },
                Duration::ZERO,
            )
            .await;
            assert!(StopHandle::ensure(&ctx).is_stopping());
            for _ in 0..2 {
                let error = crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
                    .await
                    .expect_err("cleanup failure must survive subsequent drains");
                assert!(error.to_string().contains("event startup resource cleanup"));
            }
        }
    }

    #[tokio::test]
    async fn persisted_iggy_route_without_installed_connector_is_refused_before_startup() {
        let db =
            crate::services::event_delivery_settings_service::event_delivery_settings_test_db()
                .await;
        let mut settings = RustokSettings::default();
        settings.events.delivery_profile = EventDeliveryProfile::Iggy;
        let ctx = ServerRuntimeContext::new(db, settings);
        let error = build_event_runtime(&ctx)
            .await
            .err()
            .expect("must refuse the uninstalled connector");
        assert!(
            error
                .to_string()
                .contains("Iggy Connector is not installed in the serving composition")
        );
        assert!(!ctx.shared_contains::<Arc<EventRuntime>>());
    }

    #[tokio::test]
    async fn cancelled_event_preparation_waiter_leaves_runtime_owned_task_for_shutdown() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let initialization = EventRuntimeInitializationLock::ensure(&ctx);
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let mut slot = initialization.lock().await;
        *slot = Some(tokio::spawn(async move {
            wait.await.unwrap();
            Err(event_runtime_shutdown_error())
        }));
        drop(slot);

        let mut caller = Box::pin(build_event_runtime(&ctx));
        assert!(futures_util::poll!(&mut caller).is_pending());
        drop(caller);
        StopHandle::ensure(&ctx).stop().await;
        assert!(
            !initialization
                .settle_for_shutdown(tokio::time::Instant::now())
                .await
        );
        assert!(initialization.lock().await.is_some());

        release.send(()).unwrap();
        assert!(
            initialization
                .settle_for_shutdown(tokio::time::Instant::now() + Duration::from_secs(1))
                .await
        );
        assert!(initialization.lock().await.is_none());
    }

    #[tokio::test]
    async fn repeated_event_runtime_call_joins_retained_preparation() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let initialization = EventRuntimeInitializationLock::ensure(&ctx);
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        let mut slot = initialization.lock().await;
        *slot = Some(tokio::spawn(async move {
            wait.await.unwrap();
            Err(Error::Message("original preparation failure".into()))
        }));
        drop(slot);

        let mut first = Box::pin(build_event_runtime(&ctx));
        assert!(futures_util::poll!(&mut first).is_pending());
        drop(first);
        release.send(()).unwrap();

        let result = build_event_runtime(&ctx).await;
        assert!(
            matches!(result, Err(error) if error.to_string().contains("original preparation failure"))
        );
        assert!(initialization.lock().await.is_none());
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
        let db =
            crate::services::event_delivery_settings_service::event_delivery_settings_test_db()
                .await;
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
        assert!(error.to_string().contains("retention_days"), "{error}");
        assert!(
            !ctx.shared_contains::<crate::services::tenant_cache_generation::TenantCacheGenerationListenerHandle>(),
            "tenant listener must not start before runtime validation succeeds"
        );
        assert!(
            !ctx.shared_contains::<crate::services::rbac_cache_invalidation::RbacCacheInvalidationListenerHandle>(),
            "RBAC listener must not start before runtime validation succeeds"
        );
        assert!(
            !ctx.shared_contains::<crate::services::cache_redis_status_monitor::CacheStatusMonitorHandle>(),
            "Redis status monitor must not start before runtime validation succeeds"
        );
    }

    #[tokio::test]
    async fn single_node_outbox_target_counts_local_root_projection_failures() {
        let local = MemoryTransport::with_capacity(8);
        let listener_bus = local.event_bus();
        let target = LocalEventDeliveryTransport::new(listener_bus.clone());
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
        let target = LocalEventDeliveryTransport::new(listener_bus.clone());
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
    async fn single_node_contract_wrapped_root_requires_acknowledged_handlers() {
        let local = MemoryTransport::with_capacity(8);
        let listener_bus = local.event_bus();
        let target = LocalEventDeliveryTransport::new(listener_bus.clone());
        let tenant_id = Uuid::from_u128(12);
        let root = EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        let envelope = ContractEventEnvelope::from_root_envelope(root.clone()).unwrap();

        // A broadcast subscriber must never substitute for the acknowledged
        // registry, even for the root family of a sealed envelope.
        let mut observer = local.subscribe();
        assert!(target.publish_contract(envelope.clone()).await.is_err());
        assert!(matches!(
            observer.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));

        let handled = Arc::new(Mutex::new(vec![]));
        let fail = Arc::new(AtomicBool::new(true));
        let running = listen_root(listener_bus, handled.clone(), fail.clone());
        assert!(target.publish_contract(envelope.clone()).await.is_err());
        assert_root_delivery(&handled.lock().unwrap(), &[&root]);

        fail.store(false, Ordering::SeqCst);
        target.publish_contract(envelope).await.unwrap();
        assert_root_delivery(&handled.lock().unwrap(), &[&root, &root]);
        assert!(matches!(
            observer.try_recv(),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty)
        ));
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
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    };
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

#[cfg(test)]
mod iggy;
