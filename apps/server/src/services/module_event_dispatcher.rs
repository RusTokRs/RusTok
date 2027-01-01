use rustok_auth::{
    AuthConfig, AuthLifecycleRuntime, AuthUserBackfillRuntime, OAuthAdminRuntime,
    UserAdminMutationRuntime,
};
use rustok_core::events::{DispatcherConfig, EventDispatcher};
use rustok_core::{EventBus, ModuleEventListenerContext, ModuleRegistry, ModuleRuntimeExtensions};
#[cfg(feature = "mcp-host")]
use rustok_mcp::McpManagementRuntime;
use sea_orm::DatabaseConnection;
use std::sync::Arc;

use crate::common::settings::RustokSettings;
use crate::error::{Error, Result};
use crate::services::event_transport_factory::EventRuntime;
use crate::services::server_runtime_context::{
    ServerRuntimeContext, ServerRuntimeStartReservation,
};

#[cfg(feature = "mod-blog")]
#[path = "blog_public_comments_snapshot.rs"]
mod blog_public_comments_snapshot;

/// Whether this worker host requires a live module event dispatcher. Even an
/// empty module listener set must bind an explicit registry so the transport can
/// distinguish "no local handler" from "listener registry not initialized".
#[derive(Clone, Copy)]
pub struct ModuleEventDispatcherRequirement(pub bool);

/// Host-owned lifecycle handle for the module event dispatcher.
///
/// The dispatcher is a background consumer: API/SSR/registry profiles compose
/// the same module registry but must not start local event-loop workers. When
/// started, the handle is stored in the runtime context so host shutdown can
/// request a cooperative drain and join the receive loop instead of leaking it
/// past the server. Abort remains the emergency fallback after the host drain
/// deadline.
// A separate type per worker makes registration atomic without requiring a
// Clone implementation for a JoinHandle or publishing a provisional handle.
#[cfg(feature = "mod-commerce")]
struct PaidOrderLabelWorkerReservation;
#[cfg(feature = "commerce-marketplace-financial")]
struct MarketplaceFinancialWorkerReservation;
#[cfg(feature = "mod-payment")]
struct PaymentProviderEventWorkerReservation;
struct ModuleEventDispatcherReservation;

/// One synchronous check-stop -> spawn -> publish boundary shared with
/// shutdown's dispatcher-handle snapshot. A startup reservation alone only
/// serializes competing starters; it cannot prevent a late shutdown orphan.
#[derive(Clone, Default)]
struct ModuleEventDispatcherRegistrationLock(Arc<std::sync::Mutex<()>>);

fn dispatcher_registration_lock(
    ctx: &ServerRuntimeContext,
) -> ModuleEventDispatcherRegistrationLock {
    ctx.shared_get_or_insert_with(ModuleEventDispatcherRegistrationLock::default)
}

/// Every child launched by module dispatcher startup shares this gate
/// with shutdown, not only the dispatcher's own handle.
pub(crate) fn take_dispatcher_started_worker_for_shutdown<T>(
    ctx: &ServerRuntimeContext,
) -> Option<T>
where
    T: 'static + Send + Sync,
{
    let lock = dispatcher_registration_lock(ctx);
    let _guard = lock
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ctx.shared_take::<T>()
}

pub(crate) fn take_module_dispatcher_for_shutdown(
    ctx: &ServerRuntimeContext,
) -> Option<ModuleEventDispatcherHandle> {
    take_dispatcher_started_worker_for_shutdown(ctx)
}

pub struct ModuleEventDispatcherHandle {
    running: rustok_core::RunningDispatcher,
}

impl ModuleEventDispatcherHandle {
    #[cfg(test)]
    pub(crate) fn for_acceptance(running: rustok_core::RunningDispatcher) -> Self {
        Self { running }
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self {
            running: EventDispatcher::new(EventBus::new()).start(),
        }
    }

    pub fn is_finished(&self) -> bool {
        self.running.is_finished()
    }

    pub fn request_stop(&self) {
        self.running.request_stop();
    }

    pub fn abort(&self) {
        self.running.abort();
    }

    pub fn abort_handle(&self) -> tokio::task::AbortHandle {
        self.running.abort_handle()
    }

    pub async fn join(self) -> std::result::Result<(), tokio::task::JoinError> {
        self.running.join().await
    }

    pub(crate) fn into_task(self) -> tokio::task::JoinHandle<()> {
        self.running.into_join_handle()
    }
}

fn module_event_dispatcher_enabled(settings: &RustokSettings) -> bool {
    settings.runtime.runs_background_workers()
}

/// A published handle alone is not readiness: the listener requirement
/// must also have been registered, and the dispatcher loop must still run.
fn existing_module_dispatcher_status(ctx: &ServerRuntimeContext) -> Option<Result<()>> {
    let running =
        ctx.shared_map::<ModuleEventDispatcherHandle, _>(|handle| !handle.is_finished())?;
    let required = ctx
        .shared_get::<ModuleEventDispatcherRequirement>()
        .is_some_and(|requirement| requirement.0);
    Some(if running && required {
        Ok(())
    } else {
        Err(Error::Message(
            "module event dispatcher exists but is not ready or has terminated".to_string(),
        ))
    })
}

/// Distinguish a dispatcher already ready in the runtime from one still
/// being built by another caller. An in-flight reservation is *not* readiness:
/// the owner can still fail before it registers its handle and listener flag.
fn claim_module_dispatcher_start(
    ctx: &ServerRuntimeContext,
) -> Result<Option<ServerRuntimeStartReservation<'_, ModuleEventDispatcherReservation>>> {
    if crate::services::app_lifecycle::StopHandle::ensure(ctx).is_stopping() {
        return Err(Error::Message(
            "server shutdown started before module dispatcher initialization".to_string(),
        ));
    }
    if let Some(existing) = existing_module_dispatcher_status(ctx) {
        existing?;
        return Ok(None);
    }

    let Some(claim) =
        ServerRuntimeStartReservation::try_claim(ctx, ModuleEventDispatcherReservation)
    else {
        // The first starter may have published its handle between our
        // preflight and the failed atomic claim. Its ready listener flag must
        // also exist before another caller may report successful startup.
        if let Some(existing) = existing_module_dispatcher_status(ctx) {
            existing?;
            return Ok(None);
        }
        return Err(Error::Message(
            "module event dispatcher startup is already in progress; retry".to_string(),
        ));
    };
    Ok(Some(claim))
}

pub fn spawn_module_event_dispatcher(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    extensions: Arc<ModuleRuntimeExtensions>,
) -> Result<()> {
    tracing::debug!("Spawning module event dispatcher");
    // Preflight the required event runtime before starting any module-owned
    // worker. Previously an absent EventRuntime returned an error only after
    // payment/commerce/media recovery tasks had already been spawned.
    let event_bus = if module_event_dispatcher_enabled(ctx.settings()) {
        Some(
            ctx.shared_get::<Arc<EventRuntime>>()
                .ok_or_else(|| {
                    Error::Message(
                        "EventRuntime must be initialized before module event listeners".to_owned(),
                    )
                })?
                .listener_bus
                .clone(),
        )
    } else {
        None
    };

    #[cfg(all(feature = "mod-taxonomy", feature = "mod-media"))]
    if extensions.contains::<rustok_distribution::TaxonomyCategoryMediaRuntime>()
        && event_bus.is_some()
        && !crate::services::event_bus::durable_transactional_writer_available(ctx)
    {
        return Err(Error::Message(
            "Category Media release requires a durable owner-transaction Events writer".into(),
        ));
    }

    let recovery_selected = extensions
        .get::<rustok_auth::recovery_email::RecoveryEmailListenerBinding>()
        .is_some();
    let recovery_configured = ctx.settings().email.durable_auth_recovery_enabled
        && !ctx.settings().runtime.is_registry_only();
    if recovery_configured != recovery_selected {
        return Err(Error::Message(if recovery_configured {
            "Configured Auth recovery email binding is missing from runtime extensions".into()
        } else {
            "Auth recovery email binding is not authorized by deployment settings".into()
        }));
    }
    // Claim ownership before enriching the runtime or registering listeners.
    // The guard releases the claim on errors, unwinds and abandoned startups.
    // A concurrent *in-progress* attempt must never be reported as success.
    let reservation =
        if event_bus.is_some() {
            match claim_module_dispatcher_start(ctx)? {
                Some(reservation) => Some(reservation),
                None => {
                    if recovery_selected
                    != ctx
                        .shared_contains::<crate::services::email::DurableRecoveryEmailAdmission>()
                {
                    return Err(Error::Message(
                        "Auth recovery email admission cannot change for a live dispatcher".into(),
                    ));
                }
                    #[cfg(all(feature = "mod-taxonomy", feature = "mod-media"))]
                    {
                        use rustok_distribution::TaxonomyCategoryMediaRuntime;
                        let previous = ctx.shared_get::<Arc<ModuleRuntimeExtensions>>().and_then(
                            |extensions| extensions.get::<TaxonomyCategoryMediaRuntime>().cloned(),
                        );
                        let requested = extensions.get::<TaxonomyCategoryMediaRuntime>();
                        let same = match (previous.as_ref(), requested) {
                            (None, None) => true,
                            (Some(previous), Some(requested)) => previous.same_binding(requested),
                            _ => false,
                        };
                        if !same {
                            return Err(Error::Message(
                            "Category Media retention binding cannot change for a live dispatcher"
                                .into(),
                        ));
                        }
                    }
                    tracing::debug!("Module event dispatcher is already registered");
                    // A previous pass may have found some optional recovery
                    // dependencies unavailable. Retry their independent startup
                    // claims even when the required dispatcher is already live.
                    return start_optional_module_recovery_workers(ctx);
                }
            }
        } else {
            None
        };

    // Record the elected recovery obligation before publishing the listener.
    // A missing handle or failed startup must not turn it into an optional task.
    if recovery_selected {
        if event_bus.is_some() {
            ctx.require_runtime_worker::<crate::services::email::RecoveryEmailWorkerHandle>();
        }
        if !registry.contains("auth") || ctx.settings().runtime.is_registry_only() {
            return Err(Error::Message(
                "Auth recovery email binding requires the Auth module on a non-registry host"
                    .into(),
            ));
        }
        validate_recovery_email_admission_prerequisites(ctx)?;
        ctx.shared_insert_if_absent(crate::services::email::DurableRecoveryEmailAdmission);
    } else if ctx.shared_contains::<crate::services::email::DurableRecoveryEmailAdmission>() {
        return Err(Error::Message(
            "Required Auth recovery email binding cannot be removed from this runtime".into(),
        ));
    }
    let extensions = enrich_runtime_extensions_after_event_start(ctx, registry, extensions);

    let Some(bus) = event_bus else {
        tracing::info!(
            host_mode = ?ctx.settings().runtime.host_mode,
            "Module event dispatcher disabled for the current runtime profile"
        );
        return Ok(());
    };
    let db = ctx.db_clone();
    let dispatcher = build_module_event_dispatcher(registry, bus, db, extensions.as_ref());

    let handler_count = dispatcher.handler_count();
    if handler_count == 0 {
        tracing::info!(
            "No module-owned event listeners registered; binding an explicit empty registry for transport routing"
        );
    }

    if crate::services::app_lifecycle::StopHandle::ensure(ctx).is_stopping() {
        return Err(Error::Message(
            "server shutdown started during module dispatcher initialization".to_string(),
        ));
    }
    // Publication is the commit boundary for local startup ownership.
    // On any earlier failure, the RAII guard automatically permits retry.
    start_module_event_dispatcher(ctx, dispatcher, handler_count)?;
    if let Some(reservation) = reservation {
        reservation.commit();
    }

    // Required dispatcher startup has succeeded. Optional recovery workers may
    // now begin their own loops; a failed dispatcher start leaves none behind.
    start_optional_module_recovery_workers(ctx)
}

/// Verify local prerequisites before a candidate binding is admitted. Split
/// API/Worker deployments still require operator evidence that all hosts use
/// the same writer, binding and retention policy.
fn validate_recovery_email_admission_prerequisites(ctx: &ServerRuntimeContext) -> Result<()> {
    use sea_orm::DbBackend;
    if ctx.db().get_database_backend() != DbBackend::Postgres {
        return Err(Error::Message(
            "Auth recovery email runtime selection requires PostgreSQL".into(),
        ));
    }
    if !ctx
        .settings()
        .runtime
        .background_workers
        .auth_retention_enabled
    {
        return Err(Error::Message(
            "Auth recovery email admission requires Auth retention to be enabled".into(),
        ));
    }
    if !crate::services::event_bus::durable_transactional_writer_available(ctx) {
        return Err(Error::Message(
            "Auth recovery email admission requires a durable owner-transaction Events writer"
                .into(),
        ));
    }
    Ok(())
}

/// Optional recovery dependencies can become available after the dispatcher
/// itself was registered. Each child starter has an independent reservation
/// and shutdown publication fence, so retrying these starts is idempotent.
fn start_optional_module_recovery_workers(ctx: &ServerRuntimeContext) -> Result<()> {
    spawn_auth_recovery_email_worker_if_bound(ctx)?;
    #[cfg(feature = "mod-product")]
    spawn_product_media_release_worker_if_enabled(ctx)?;
    #[cfg(feature = "mod-commerce")]
    spawn_paid_order_label_worker_if_enabled(ctx)?;
    #[cfg(feature = "commerce-marketplace-financial")]
    spawn_marketplace_financial_worker_if_enabled(ctx)?;
    #[cfg(feature = "mod-payment")]
    spawn_payment_provider_event_worker_if_enabled(ctx)?;
    #[cfg(not(any(
        feature = "mod-product",
        feature = "mod-commerce",
        feature = "commerce-marketplace-financial",
        feature = "mod-payment",
    )))]
    let _ = ctx;
    Ok(())
}

fn start_module_event_dispatcher(
    ctx: &ServerRuntimeContext,
    dispatcher: EventDispatcher,
    handler_count: usize,
) -> Result<()> {
    let lock = dispatcher_registration_lock(ctx);
    let _guard = lock
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // The previous stop check in spawn_module_event_dispatcher does not
    // fence concurrent shutdown. Recheck while holding the same lock used
    // to take the handle for the shutdown drain.
    if crate::services::app_lifecycle::StopHandle::ensure(ctx).is_stopping() {
        return Err(Error::Message(
            "server shutdown started during module dispatcher registration".to_string(),
        ));
    }
    // The listener registry is part of the transport contract even when it is
    // intentionally empty: remote-only sealed events may proceed, while
    // required local families still fail closed when no handler is registered.
    let running = dispatcher.start_with_contract_delivery()?;
    // Publish the required-listener flag only after the dispatcher actually
    // starts; a failed start is not a running/healthy listener registry.
    ctx.shared_insert(ModuleEventDispatcherHandle { running });
    ctx.shared_insert(ModuleEventDispatcherRequirement(true));
    tracing::info!(handler_count, "Module event dispatcher initialized");
    Ok(())
}

#[cfg(feature = "commerce-marketplace-financial")]
type MarketplaceCheckoutOrderProjection =
    std::sync::Arc<dyn rustok_order_ports::CheckoutOrderProjectionReadPort>;

/// Select the very same checkout projection contract for event delivery, durable
/// recovery and the later host composition. A separately selected Order
/// authority cannot imply an embedded projection.
#[cfg(feature = "commerce-marketplace-financial")]
fn select_marketplace_checkout_order_projection(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    extensions: &ModuleRuntimeExtensions,
    order_runtime: rustok_order::OrderServiceRuntime,
) -> Option<MarketplaceCheckoutOrderProjection> {
    type Binding = rustok_order_ports::OrderCommerceBinding;
    type Read = MarketplaceCheckoutOrderProjection;
    if !registry.contains("commerce")
        || !registry.contains("order")
        || ctx.settings().runtime.is_registry_only()
    {
        return None;
    }
    if let Some(explicit) = extensions.get::<Option<Read>>() {
        return explicit.clone();
    }
    if let Some(selected) = extensions
        .get::<Binding>()
        .and_then(|binding| binding.checkout_order_projection())
        .or_else(|| extensions.get::<Read>().cloned())
    {
        return Some(selected);
    }
    if let Some(explicit) = ctx.shared_get::<Option<Read>>() {
        return explicit;
    }
    if let Some(selected) = ctx
        .shared_get::<Binding>()
        .and_then(|binding| binding.checkout_order_projection())
        .or_else(|| ctx.shared_get::<Read>())
    {
        return Some(selected);
    }
    if extensions.contains::<Binding>()
        || extensions.contains::<rustok_order_ports::CheckoutOrderLifecycleBinding>()
        || extensions.contains::<std::sync::Arc<dyn rustok_order_ports::OrderReadPort>>()
        || ctx.shared_contains::<Binding>()
        || ctx.shared_contains::<rustok_order_ports::CheckoutOrderLifecycleBinding>()
        || ctx.shared_contains::<std::sync::Arc<dyn rustok_order_ports::OrderReadPort>>()
    {
        return None;
    }
    extensions
        .get::<rustok_core::events::TransactionalEventBus>()
        .cloned()
        .map(|events| {
            rustok_order::in_process_checkout_order_projection_read_port(
                ctx.db_clone(),
                events,
                Some(order_runtime),
            )
        })
}

#[cfg(feature = "commerce-marketplace-financial")]
fn select_marketplace_payment_admin_read(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    extensions: &ModuleRuntimeExtensions,
) -> Option<crate::services::commerce_provider_runtime::SelectedPaymentAdminRead> {
    use crate::services::commerce_provider_runtime::{
        SelectedPaymentAdminRead, select_payment_admin_read,
    };
    use rustok_commerce::graphql_runtime::CommercePaymentReadRuntime;
    use rustok_payment_ports::{PaymentAdminReadRuntime, PaymentCommerceBinding};
    type Read = SelectedPaymentAdminRead;
    let enabled = registry.contains("commerce")
        && registry.contains("payment")
        && !ctx.settings().runtime.is_registry_only();
    let local = extensions
        .get::<Option<Read>>()
        .cloned()
        .or_else(|| {
            extensions
                .get::<PaymentCommerceBinding>()
                .and_then(|binding| binding.admin_read())
                .map(Some)
        })
        .or_else(|| extensions.get::<Read>().cloned().map(Some))
        .or_else(|| {
            extensions
                .get::<PaymentAdminReadRuntime>()
                .map(|runtime| runtime.selected_read_port())
        })
        .or_else(|| {
            extensions
                .get::<CommercePaymentReadRuntime>()
                .map(|runtime| runtime.selected_admin_read_port())
        });
    select_payment_admin_read(ctx, enabled, local)
}

#[cfg(feature = "commerce-marketplace-financial")]
fn select_marketplace_payment_event_read(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    extensions: &ModuleRuntimeExtensions,
) -> Option<crate::services::commerce_provider_runtime::SelectedPaymentEventRead> {
    use crate::services::commerce_provider_runtime::{
        SelectedPaymentEventRead, select_payment_event_read,
    };
    use rustok_payment_ports::PaymentCommerceBinding;
    let enabled = registry.contains("commerce")
        && registry.contains("payment")
        && !ctx.settings().runtime.is_registry_only();
    let local = extensions
        .get::<Option<SelectedPaymentEventRead>>()
        .cloned()
        .or_else(|| {
            extensions
                .get::<PaymentCommerceBinding>()
                .and_then(|binding| binding.provider_event_read())
                .map(Some)
        })
        .or_else(|| {
            extensions
                .get::<SelectedPaymentEventRead>()
                .cloned()
                .map(Some)
        });
    select_payment_event_read(ctx, enabled, local)
}

fn enrich_runtime_extensions_after_event_start(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    extensions: Arc<ModuleRuntimeExtensions>,
) -> Arc<ModuleRuntimeExtensions> {
    let _ = registry; // marketplace selection is feature-gated
    let mut enriched = extensions.as_ref().clone();
    enriched.insert(crate::services::event_bus::transactional_event_bus_from_context(ctx));

    #[cfg(feature = "mod-pages")]
    {
        let cache = crate::services::cache_runtime::ensure_cache_service(ctx);
        let provider =
            Arc::new(crate::services::pages_cache_invalidation::ServerPagesCachePort::new(&cache));
        if ctx
            .shared_get::<Arc<EventRuntime>>()
            .is_some_and(|runtime| {
                runtime.delivery_profile
                    == crate::common::settings::EventDeliveryProfile::OutboxIggy
            })
        {
            enriched.insert(rustok_pages::PagesCacheInvalidationRuntime::new(
                provider.clone(),
            ));
        }
        enriched.insert(rustok_pages::PagesCacheReadRuntime::new(provider));
    }

    #[cfg(feature = "commerce-marketplace-financial")]
    {
        // Share the same explicitly selected native Flex participant with event
        // handlers, checkout, and the server's later HTTP/GraphQL composition.
        let order_runtime = enriched
            .get::<rustok_order::OrderServiceRuntime>()
            .cloned()
            .or_else(|| ctx.shared_get::<rustok_order::OrderServiceRuntime>())
            .unwrap_or_else(|| {
                let participant = enriched
                    .get::<flex_ports::SharedFlexAttachedValuesTransactionPort<
                        sea_orm::DatabaseTransaction,
                    >>()
                    .cloned()
                    .unwrap_or_else(|| {
                        ctx.shared_get_or_insert_with(|| {
                            flex::in_process_attached_values_transaction_port(
                                enriched
                                    .get::<flex_ports::FlexDonorRegistry>()
                                    .cloned()
                                    .unwrap_or_default(),
                            )
                        })
                    });
                rustok_order::OrderServiceRuntime::new(
                    Some(participant),
                    ctx.shared_get::<Option<
                        rustok_channel_ports::SharedChannelLocalePolicyTransactionPort<
                            sea_orm::DatabaseTransaction,
                        >,
                    >>()
                    .flatten(),
                )
            });
        ctx.shared_insert(order_runtime.clone());
        enriched.insert(order_runtime.clone());
        let projection =
            select_marketplace_checkout_order_projection(ctx, registry, &enriched, order_runtime);
        enriched.insert(projection.clone());
        let payment_read = select_marketplace_payment_admin_read(ctx, registry, &enriched);
        // Publish the exact optional selection for HTTP/GraphQL, paid event
        // listeners, refund/chargeback observers and recovery workers.
        ctx.shared_insert(payment_read.clone());
        enriched.insert(payment_read.clone());
        let payment_event_read = select_marketplace_payment_event_read(ctx, registry, &enriched);
        ctx.shared_insert(payment_event_read.clone());
        enriched.insert(payment_event_read.clone());
        let financial_runtime =
            crate::services::commerce_provider_runtime::ensure_marketplace_financial_runtime(ctx)
                .with_order_projection(projection)
                .with_payment_read(payment_read)
                .with_payment_event_read(payment_event_read);
        ctx.shared_insert(financial_runtime.clone());
        enriched.insert(financial_runtime.clone());

        #[cfg(feature = "mod-payment")]
        {
            let observers = ctx.shared_get_or_insert(
                financial_runtime.payment_provider_event_observers(ctx.db_clone()),
            );
            enriched.insert(observers);
        }
    }

    let enriched = Arc::new(enriched);
    ctx.shared_insert(enriched.clone());
    enriched
}

/// All dispatcher-owned recovery constructors are synchronous. Serialize the
/// liveness check, reservation and publication with shutdown's handle take.
fn start_recovery_worker<T, R>(
    ctx: &ServerRuntimeContext,
    worker_name: &'static str,
    marker: R,
    is_finished: impl FnOnce(&T) -> bool,
    spawn: impl FnOnce(tokio::sync::watch::Receiver<bool>) -> Option<T>,
) -> Result<()>
where
    T: 'static + Send + Sync,
    R: 'static + Send + Sync,
{
    if !ctx.settings().runtime.runs_background_workers() {
        return Ok(());
    }
    let stop = crate::services::app_lifecycle::StopHandle::ensure(ctx);
    let registration = dispatcher_registration_lock(ctx);
    let _registration_guard = registration
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if crate::services::server_runtime_context::published_worker_running::<T>(
        ctx,
        worker_name,
        is_finished,
    )? {
        return Ok(());
    }
    let Some(reservation) = ServerRuntimeStartReservation::try_claim(ctx, marker) else {
        return Err(Error::Message(format!(
            "{worker_name} startup reservation exists without a live handle"
        )));
    };
    if stop.is_stopping() {
        return Err(Error::Message(format!(
            "{worker_name} startup interrupted by server shutdown"
        )));
    }
    if let Some(handle) = spawn(stop.subscribe()) {
        ctx.shared_insert(handle);
        reservation.commit();
    }
    // Absent optional dependencies release the reservation for a later retry.
    Ok(())
}

fn spawn_auth_recovery_email_worker_if_bound(ctx: &ServerRuntimeContext) -> Result<()> {
    use crate::services::email::{RecoveryEmailWorkerHandle, spawn_recovery_email_worker};
    use rustok_auth::recovery_email::RecoveryEmailListenerBinding;
    struct RecoveryEmailWorkerReservation;
    let binding = ctx
        .shared_get::<Arc<ModuleRuntimeExtensions>>()
        .and_then(|extensions| extensions.get::<RecoveryEmailListenerBinding>().cloned());
    let Some(binding) = binding else {
        if ctx.runtime_worker_required::<RecoveryEmailWorkerHandle>() {
            return Err(Error::Message(
                "Required Auth recovery email binding is unavailable".into(),
            ));
        }
        return Ok(());
    };
    // Listener registration is immutable for this dispatcher generation.
    // A late extension alone cannot authorize a recovery-only installation.
    if !ctx.runtime_worker_required::<RecoveryEmailWorkerHandle>() {
        return Err(Error::Message(
            "Auth recovery email binding was not elected with the module dispatcher".into(),
        ));
    }
    start_recovery_worker(
        ctx,
        "Auth recovery email owner recovery",
        RecoveryEmailWorkerReservation,
        RecoveryEmailWorkerHandle::is_finished,
        |stop| Some(spawn_recovery_email_worker(ctx.db_clone(), binding, stop)),
    )
}

#[cfg(feature = "mod-commerce")]
type PaidLabelRecovery = Arc<dyn rustok_fulfillment_ports::PaidOrderLabelRecoveryPort>;

#[cfg(feature = "mod-commerce")]
fn select_paid_order_label_recovery(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    extensions: &ModuleRuntimeExtensions,
) -> Option<PaidLabelRecovery> {
    use rustok_fulfillment_ports::{
        FulfillmentAdminCreateCommandBinding, FulfillmentAdminCreateCommandPort,
        FulfillmentAdminCreateCommandRuntime, PaidOrderLabelRecoveryBinding,
    };
    type AdminCreate = Arc<dyn FulfillmentAdminCreateCommandPort>;
    if !registry.contains("commerce")
        || !registry.contains("fulfillment")
        || ctx.settings().runtime.is_registry_only()
    {
        return None;
    }
    if let Some(explicit) = extensions.get::<Option<PaidLabelRecovery>>() {
        return explicit.clone();
    }
    if let Some(registered) = extensions
        .get::<PaidOrderLabelRecoveryBinding>()
        .and_then(|binding| binding.port())
        .or_else(|| extensions.get::<PaidLabelRecovery>().cloned())
    {
        return Some(registered);
    }
    if let Some(explicit) = ctx.shared_get::<Option<PaidLabelRecovery>>() {
        return explicit;
    }
    if let Some(registered) = ctx
        .shared_get::<PaidOrderLabelRecoveryBinding>()
        .and_then(|binding| binding.port())
        .or_else(|| ctx.shared_get::<PaidLabelRecovery>())
    {
        return Some(registered);
    }
    // An independently selected create command may represent a different
    // owner authority. Never infer the corresponding discovery queue or
    // authorize a second local writer from that selection alone.
    if extensions.contains::<Option<AdminCreate>>()
        || extensions.contains::<AdminCreate>()
        || extensions.contains::<FulfillmentAdminCreateCommandRuntime>()
        || extensions
            .get::<FulfillmentAdminCreateCommandBinding>()
            .and_then(|binding| binding.writer())
            .is_some()
        || ctx.shared_contains::<Option<AdminCreate>>()
        || ctx.shared_contains::<AdminCreate>()
        || ctx.shared_contains::<FulfillmentAdminCreateCommandRuntime>()
        || ctx
            .shared_get::<FulfillmentAdminCreateCommandBinding>()
            .and_then(|binding| binding.writer())
            .is_some()
    {
        return None;
    }
    extensions
        .get::<rustok_fulfillment::providers::FulfillmentProviderRegistry>()
        .cloned()
        .map(|registry| {
            rustok_fulfillment::in_process_paid_order_label_recovery_port(ctx.db_clone(), registry)
        })
}

#[cfg(feature = "mod-commerce")]
type PaidOrderAdmission = Arc<dyn rustok_order_ports::PaidOrderAdmissionReadPort>;

#[cfg(feature = "mod-commerce")]
fn select_paid_order_admission(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    extensions: &ModuleRuntimeExtensions,
) -> Option<PaidOrderAdmission> {
    if !registry.contains("commerce")
        || !registry.contains("fulfillment")
        || !registry.contains("order")
        || ctx.settings().runtime.is_registry_only()
    {
        return None;
    }
    if let Some(explicit) = extensions.get::<Option<PaidOrderAdmission>>() {
        return explicit.clone();
    }
    if let Some(registered) = extensions
        .get::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.paid_order_admission())
        .or_else(|| extensions.get::<PaidOrderAdmission>().cloned())
    {
        return Some(registered);
    }
    if let Some(explicit) = ctx.shared_get::<Option<PaidOrderAdmission>>() {
        return explicit;
    }
    if let Some(registered) = ctx
        .shared_get::<rustok_order_ports::OrderCommerceBinding>()
        .and_then(|binding| binding.paid_order_admission())
        .or_else(|| ctx.shared_get::<PaidOrderAdmission>())
    {
        return Some(registered);
    }
    // A separately registered Order owner may not share native storage.
    // No local subset reader is inferred for that authority.
    if extensions.contains::<rustok_order_ports::OrderCommerceBinding>()
        || extensions.contains::<Arc<dyn rustok_order_ports::OrderReadPort>>()
        || extensions.contains::<rustok_order_ports::CheckoutOrderLifecycleBinding>()
        || ctx.shared_contains::<rustok_order_ports::OrderCommerceBinding>()
        || ctx.shared_contains::<Arc<dyn rustok_order_ports::OrderReadPort>>()
        || ctx.shared_contains::<rustok_order_ports::CheckoutOrderLifecycleBinding>()
    {
        return None;
    }
    #[cfg(feature = "mod-order")]
    {
        Some(rustok_order::in_process_paid_order_admission_read_port(
            ctx.db_clone(),
        ))
    }
    #[cfg(not(feature = "mod-order"))]
    {
        None
    }
}

#[cfg(feature = "mod-commerce")]
fn spawn_paid_order_label_worker_if_enabled(ctx: &ServerRuntimeContext) -> Result<()> {
    use crate::services::paid_order_label_worker::{
        PaidOrderCreateLabelWorkerHandle, spawn_paid_order_create_label_worker,
    };
    start_recovery_worker(
        ctx,
        "Paid-order label recovery worker",
        PaidOrderLabelWorkerReservation,
        PaidOrderCreateLabelWorkerHandle::is_finished,
        |stop_rx| spawn_paid_order_create_label_worker(ctx.clone(), stop_rx),
    )
}

#[cfg(feature = "commerce-marketplace-financial")]
fn spawn_marketplace_financial_worker_if_enabled(ctx: &ServerRuntimeContext) -> Result<()> {
    use crate::services::marketplace_financial_worker::{
        MarketplaceFinancialWorkerHandle, spawn_marketplace_financial_worker,
    };
    start_recovery_worker(
        ctx,
        "Marketplace financial recovery worker",
        MarketplaceFinancialWorkerReservation,
        MarketplaceFinancialWorkerHandle::is_finished,
        |stop_rx| spawn_marketplace_financial_worker(ctx.clone(), stop_rx),
    )
}

#[cfg(feature = "mod-payment")]
fn spawn_payment_provider_event_worker_if_enabled(ctx: &ServerRuntimeContext) -> Result<()> {
    use crate::services::payment_provider_event_worker::{
        PaymentProviderEventWorkerHandle, spawn_payment_provider_event_worker,
    };
    start_recovery_worker(
        ctx,
        "Payment provider event recovery worker",
        PaymentProviderEventWorkerReservation,
        PaymentProviderEventWorkerHandle::is_finished,
        |stop_rx| Some(spawn_payment_provider_event_worker(ctx.clone(), stop_rx)),
    )
}

/// Pure declaration generation bound to the exact selected registry.
/// No database, event transport, or host service is required during preparation.
/// It is consumed exactly once: cloning the extension values would leave
/// mutable registrations with shared Arcs during later materialization.
pub(crate) struct PreparedModuleRuntimeExtensions {
    registry: ModuleRegistry,
    extensions: ModuleRuntimeExtensions,
}

impl PreparedModuleRuntimeExtensions {
    pub(crate) fn registry(&self) -> &ModuleRegistry {
        &self.registry
    }
}

pub(crate) fn prepare_module_runtime_extensions(
    registry: &ModuleRegistry,
) -> Result<PreparedModuleRuntimeExtensions> {
    let extensions = rustok_distribution::build_runtime_extensions(registry).map_err(|error| {
        Error::Message(format!(
            "module runtime extension initialization failed: {error}"
        ))
    })?;
    Ok(PreparedModuleRuntimeExtensions {
        registry: registry.clone(),
        extensions,
    })
}

/// Detached declaration-only entrypoint for trusted consumers and fixtures.
pub fn build_shared_runtime_extensions(
    registry: &ModuleRegistry,
    _settings: &RustokSettings,
) -> Result<Arc<ModuleRuntimeExtensions>> {
    let prepared = prepare_module_runtime_extensions(registry)?;
    Ok(Arc::new(prepared.extensions))
}

/// Select both sides of the recovery contract from one immutable deployment
/// setting. Registry-only hosts never serve Auth or own its consumer.
pub(super) fn install_configured_recovery_email_binding(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    extensions: &mut ModuleRuntimeExtensions,
    auth_config: &AuthConfig,
) -> Result<()> {
    if !ctx.settings().email.durable_auth_recovery_enabled
        || ctx.settings().runtime.is_registry_only()
    {
        return Ok(());
    }
    if !registry.contains("auth") {
        return Err(Error::Message(
            "Configured Auth recovery email requires the Auth module".into(),
        ));
    }
    validate_recovery_email_admission_prerequisites(ctx)?;
    extensions.insert(crate::services::email::recovery_email_listener_binding(
        ctx,
        auth_config.clone(),
    ));
    Ok(())
}

#[cfg(all(feature = "mod-taxonomy", feature = "mod-media"))]
fn install_category_media_retention_binding(
    ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    extensions: &mut ModuleRuntimeExtensions,
) -> Result<()> {
    use rustok_distribution::TaxonomyCategoryMediaRuntime;
    use rustok_media::{
        MediaAssetPorts, MediaAssetReadPort, MediaAssetWritePort, MediaPublicImageProvider,
    };

    let Some(binding) = ctx.shared_get::<TaxonomyCategoryMediaRuntime>() else {
        return Ok(());
    };
    if ctx.settings().runtime.is_registry_only()
        || !registry.contains("taxonomy")
        || !registry.contains("media")
    {
        return Err(Error::Message("Category Media retention requires selected Taxonomy and Media owners on a non-registry host".into()));
    }
    let mismatch = || {
        Error::Message(
            "Category Media retention binding does not match selected Media authority".into(),
        )
    };
    let public = extensions
        .get::<MediaPublicImageProvider>()
        .cloned()
        .ok_or_else(mismatch)?;
    let assets = extensions
        .get::<MediaAssetPorts>()
        .cloned()
        .or_else(|| ctx.shared_get::<MediaAssetPorts>())
        .ok_or_else(mismatch)?;
    // A partial or competing provider must not be silently overwritten by
    // the selected pair. Check both extension and deployment publications.
    if ctx
        .shared_get::<MediaAssetPorts>()
        .is_some_and(|other| !binding.matches_selected(&public, &other))
        || extensions
            .get::<Arc<dyn MediaAssetReadPort>>()
            .is_some_and(|port| !Arc::ptr_eq(port, &assets.read()))
        || extensions
            .get::<Arc<dyn MediaAssetWritePort>>()
            .is_some_and(|port| !Arc::ptr_eq(port, &assets.write()))
        || ctx
            .shared_get::<Arc<dyn MediaAssetReadPort>>()
            .is_some_and(|port| !Arc::ptr_eq(&port, &assets.read()))
        || ctx
            .shared_get::<Arc<dyn MediaAssetWritePort>>()
            .is_some_and(|port| !Arc::ptr_eq(&port, &assets.write()))
    {
        return Err(mismatch());
    }
    binding
        .register_selected(extensions, &public, &assets)
        .map_err(|error| Error::Message(error.to_string()))
}

/// The Forum adapters depend on public owner ports but must not be
/// published for an optional module that is merely compiled into the binary.
#[cfg(feature = "mod-forum")]
fn install_selected_forum_facts(
    runtime_ctx: &ServerRuntimeContext,
    registry: &ModuleRegistry,
    extensions: &mut ModuleRuntimeExtensions,
) -> Result<()> {
    if registry.contains("forum") {
        let db = runtime_ctx.db_clone();
        #[cfg(feature = "mod-groups")]
        let groups =
            crate::services::forum_audience_group_facts::ServerForumAudienceGroupFactsPort::shared(
                db.clone(),
                registry,
            );
        #[cfg(not(feature = "mod-groups"))]
        let groups = None;

        let audience_facts =
            crate::services::forum_audience_facts::ServerForumAudienceFactsPort::shared(
                db.clone(),
                groups,
            );
        let posting_policy_facts = crate::services::forum_posting_policy_facts::ServerForumPostingPolicyFactsComposer::shared(
            db,
            audience_facts.clone(),
        )
        .map_err(|error| {
            Error::Message(format!(
                "Forum posting policy fact composition failed: {}",
                error.code
            ))
        })?;
        let recipient_context = crate::services::forum_notification_recipient_context::ServerForumNotificationRecipientContextPort::shared(
            runtime_ctx,
            registry,
        )?;
        // Publish the three related adapters only after construction succeeds.
        extensions.insert(audience_facts);
        extensions.insert(posting_policy_facts);
        extensions.insert(recipient_context);
    }
    Ok(())
}

/// Source factories are declarations from other owners. They should be
/// materialized only when this deployment actually owns Notifications.
#[cfg(feature = "mod-notifications")]
fn install_selected_notification_sources(
    db: &DatabaseConnection,
    registry: &ModuleRegistry,
    extensions: &mut ModuleRuntimeExtensions,
) -> Result<()> {
    if registry.contains("notifications") {
        let host =
            extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
        rustok_notifications::api::materialize_notification_source_registry(extensions, &host)
            .map_err(|error| {
                Error::Message(format!(
                    "notification source provider materialization failed: {error}"
                ))
            })?;
    }
    Ok(())
}

/// Select native Product-owned background capabilities (translation and Brand
/// lifecycle). A remote owner or mixed profile must never gain a hidden local
/// mutation or read path merely because the Product crate is linked.
#[cfg(feature = "mod-product")]
fn install_selected_product_owner_extensions(
    runtime_ctx: &ServerRuntimeContext,
    extensions: &mut ModuleRuntimeExtensions,
) -> Result<()> {
    use rustok_product::{
        ProductCatalogCommandRuntime, ProductCatalogReadProfile, ProductCatalogReadRuntime,
    };

    let read = extensions
        .get::<ProductCatalogReadRuntime>()
        .cloned()
        .ok_or_else(|| Error::Message("selected Product read runtime is unavailable".into()))?;
    if read.profile() != ProductCatalogReadProfile::EmbeddedNative {
        return Ok(());
    }
    let declared_command = extensions.get::<ProductCatalogCommandRuntime>().cloned();
    let configured_command = runtime_ctx.shared_get::<ProductCatalogCommandRuntime>();
    if let (Some(declared), Some(configured)) = (&declared_command, &configured_command)
        && declared.profile() != configured.profile()
    {
        return Err(Error::Message(
            "Product command deployment conflicts with the declared runtime".into(),
        ));
    }
    let command = declared_command.or(configured_command).unwrap_or_else(|| {
        ProductCatalogCommandRuntime::in_process(
            runtime_ctx.db_clone(),
            crate::services::event_bus::transactional_event_bus_from_context(runtime_ctx),
        )
    });
    // Bind cleanup to the actual selected native command owner; a remote
    // Product profile must not silently mutate the local Product storage.
    command.register_brand_lifecycle_authority(extensions);
    command
        .register_translation_target_providers(&read, extensions)
        .map_err(|error| {
            Error::Message(format!(
                "selected Product Translation target provider registration failed: {error}"
            ))
        })
}

#[cfg(feature = "mod-media")]
fn has_selected_media_asset_authority(
    ctx: &ServerRuntimeContext,
    extensions: &ModuleRuntimeExtensions,
) -> bool {
    use rustok_media::{
        MediaAdminProvider, MediaAssetPorts, MediaAssetReadPort, MediaAssetWritePort,
    };
    extensions.contains::<MediaAssetPorts>()
        || extensions.contains::<Arc<dyn MediaAssetReadPort>>()
        || extensions.contains::<Arc<dyn MediaAssetWritePort>>()
        || extensions.contains::<MediaAdminProvider>()
        || ctx.shared_contains::<MediaAssetPorts>()
        || ctx.shared_contains::<Arc<dyn MediaAssetReadPort>>()
        || ctx.shared_contains::<Arc<dyn MediaAssetWritePort>>()
        || ctx.shared_contains::<MediaAdminProvider>()
}

#[cfg(feature = "mod-media")]
fn install_selected_media_translation_target(
    ctx: &ServerRuntimeContext,
    extensions: &mut ModuleRuntimeExtensions,
) -> Result<()> {
    // An explicit translation provider may be supplied by the selected owner.
    // Asset/admin ports do not expose the exact-locale translation contract.
    let existing = rustok_translation_targets::translation_target_registry(extensions).is_some_and(
        |registry| {
            registry.descriptors().iter().any(|descriptor| {
                descriptor.owner_slug.as_str() == "media"
                    && descriptor.resource_kind.as_str() == "asset"
            })
        },
    );
    if existing || has_selected_media_asset_authority(ctx, extensions) {
        return Ok(());
    }
    if let Some(storage) = ctx.shared_get::<rustok_storage::StorageRuntime>() {
        let provider = rustok_media::MediaTranslationTargetProvider::new(Arc::new(
            rustok_media::MediaService::new(ctx.db_clone(), storage),
        ));
        rustok_translation_targets::register_translation_target_provider(extensions, provider)
            .map_err(|error| {
                Error::Message(format!(
                    "Media translation target provider registration failed: {error}"
                ))
            })?;
    }
    Ok(())
}

/// Test-facing detached builder, using the same two phases as the serving host.
#[cfg(test)]
fn build_shared_runtime_extensions_with_host_providers(
    registry: &ModuleRegistry,
    settings: &RustokSettings,
    runtime_ctx: ServerRuntimeContext,
    auth_config: AuthConfig,
) -> Result<Arc<ModuleRuntimeExtensions>> {
    let prepared = prepare_module_runtime_extensions(registry)?;
    materialize_prepared_runtime_extensions_with_host_providers(
        prepared,
        settings,
        runtime_ctx,
        auth_config,
    )
    .map(Arc::new)
}

pub(super) fn materialize_prepared_runtime_extensions_with_host_providers(
    prepared: PreparedModuleRuntimeExtensions,
    // Only these optional owner adapters distinguish the registry-only host mode.
    #[cfg(any(feature = "mod-tax", feature = "mod-cart", feature = "mod-product"))]
    settings: &RustokSettings,
    #[cfg(not(any(feature = "mod-tax", feature = "mod-cart", feature = "mod-product")))]
    _: &RustokSettings,
    runtime_ctx: ServerRuntimeContext,
    auth_config: AuthConfig,
) -> Result<ModuleRuntimeExtensions> {
    let PreparedModuleRuntimeExtensions {
        registry,
        mut extensions,
    } = prepared;
    let registry = &registry;
    // Background dispatch uses the same effective tenant policy as HTTP.
    extensions.insert(
        crate::services::effective_module_policy::ServerEffectiveModulePolicyReader::shared(
            runtime_ctx.db_clone(),
            registry.clone(),
        ),
    );
    install_configured_recovery_email_binding(
        &runtime_ctx,
        registry,
        &mut extensions,
        &auth_config,
    )?;
    let db = runtime_ctx.db_clone();

    #[cfg(all(feature = "mod-flex", feature = "mod-accounting"))]
    if registry.contains("flex") && registry.contains("accounting") {
        type Schema =
            flex_ports::SharedFlexGenericSchemaTransactionPort<sea_orm::DatabaseTransaction>;
        type Owner = rustok_accounting_ports::SharedAccountingDocumentAnnotationsPort<
            sea_orm::DatabaseTransaction,
        >;
        // An explicit disabled provider is authoritative: do not rebuild a
        // local service behind it. Bind the selected pair only at composition.
        let schema = runtime_ctx
            .shared_get::<Option<Schema>>()
            .or_else(|| runtime_ctx.shared_get::<Schema>().map(Some))
            .or_else(|| extensions.get::<Option<Schema>>().cloned())
            .or_else(|| extensions.get::<Schema>().cloned().map(Some))
            .unwrap_or_else(|| {
                Some(flex::in_process_generic_schema_transaction_port(
                    extensions
                        .get::<flex_ports::FlexDonorRegistry>()
                        .cloned()
                        .unwrap_or_default(),
                ))
            });
        let owner = runtime_ctx
            .shared_get::<Option<Owner>>()
            .or_else(|| runtime_ctx.shared_get::<Owner>().map(Some))
            .or_else(|| extensions.get::<Option<Owner>>().cloned())
            .or_else(|| extensions.get::<Owner>().cloned().map(Some))
            .unwrap_or_else(|| {
                schema
                    .clone()
                    .map(rustok_accounting::in_process_document_annotations_port)
            });
        runtime_ctx.shared_insert(schema.clone());
        runtime_ctx.shared_insert(owner.clone());
        extensions.insert(schema.clone());
        extensions.insert(owner.clone());
        if let Some(schema) = schema {
            runtime_ctx.shared_insert(schema.clone());
            extensions.insert(schema);
        }
        if let Some(owner) = owner {
            runtime_ctx.shared_insert(owner.clone());
            extensions.insert(owner);
        }
    }

    // The embedded Channel transaction participant is selected separately
    // from a delivery snapshot. An explicitly withdrawn transaction binding
    // must not be reconstructed from the delivery reader or Tenant.
    type ChannelTransactionLocales = rustok_channel_ports::SharedChannelLocalePolicyTransactionPort<
        sea_orm::DatabaseTransaction,
    >;
    let channel_transaction_locales = if registry.contains("channel") {
        runtime_ctx
            .shared_get::<Option<ChannelTransactionLocales>>()
            .or_else(|| {
                extensions
                    .get::<Option<ChannelTransactionLocales>>()
                    .cloned()
            })
            .or_else(|| {
                runtime_ctx
                    .shared_get::<ChannelTransactionLocales>()
                    .map(Some)
            })
            .or_else(|| {
                extensions
                    .get::<ChannelTransactionLocales>()
                    .cloned()
                    .map(Some)
            })
            .unwrap_or_else(|| {
                Some(
                rustok_channel::locale_policy::in_process_channel_locale_policy_transaction_port(),
            )
            })
    } else {
        None
    };
    runtime_ctx.shared_insert(channel_transaction_locales.clone());
    extensions.insert(channel_transaction_locales);

    #[cfg(feature = "mod-flex")]
    if let Some(donors) = extensions
        .get::<flex_ports::FlexDonorRegistry>()
        .cloned()
        .filter(|donors| {
            registry.contains("flex")
                && donors
                    .iter()
                    .any(|donor| donor.storage == flex_ports::FlexDonorStorage::FlexValues)
        })
    {
        type Storage = flex_ports::SharedFlexGenericAttachedValuesTransactionPort<
            sea_orm::DatabaseTransaction,
        >;
        type Admission =
            flex_ports::SharedFlexGenericDonorAdmissionPort<sea_orm::DatabaseTransaction>;
        let storage = extensions
            .get::<Storage>()
            .cloned()
            .or_else(|| runtime_ctx.shared_get::<Storage>())
            .unwrap_or_else(|| {
                flex::in_process_registered_generic_attached_values_transaction_port(donors.clone())
            });
        let admission = runtime_ctx
            .shared_get::<Admission>()
            .or_else(|| extensions.get::<Admission>().cloned())
            .unwrap_or_else(|| {
                super::flex_registered_donor::shared(db.clone(), registry.clone(), donors)
            });
        runtime_ctx.shared_insert(storage.clone());
        runtime_ctx.shared_insert(admission.clone());
        extensions.insert(storage);
        extensions.insert(admission);
    }

    #[cfg(feature = "mod-taxonomy")]
    if registry.contains("taxonomy") {
        use flex_ports::SharedFlexGenericAttachedValuesTransactionPort;
        use rustok_taxonomy_ports::SharedTaxonomyCategoryRevisionPort;
        type Storage = SharedFlexGenericAttachedValuesTransactionPort<sea_orm::DatabaseTransaction>;
        type Owner = SharedTaxonomyCategoryRevisionPort<sea_orm::DatabaseTransaction>;
        // Category cleanup is a lifecycle obligation even if Flex was turned
        // off for a tenant. Only the composition root binds the native owner.
        let storage = extensions
            .get::<Storage>()
            .cloned()
            .or_else(|| runtime_ctx.shared_get::<Storage>())
            .unwrap_or_else(|| {
                flex::in_process_registered_generic_attached_values_transaction_port(
                    extensions
                        .get::<flex_ports::FlexDonorRegistry>()
                        .cloned()
                        .unwrap_or_default(),
                )
            });
        let owner = extensions
            .get::<Owner>()
            .cloned()
            .or_else(|| runtime_ctx.shared_get::<Owner>())
            .unwrap_or_else(rustok_taxonomy::in_process_taxonomy_category_revision_port);
        let cleanup: rustok_taxonomy::SharedTaxonomyCategoryDeleteCleanupPort = Arc::new(
            crate::services::flex_attached_values::FlexTaxonomyCategoryDeleteCleanup::new(
                storage.clone(),
            ),
        );
        let category = crate::services::flex_attached_values::CategoryFlexRuntime::new(
            storage.clone(),
            owner.clone(),
        );
        runtime_ctx.shared_insert(cleanup.clone());
        runtime_ctx.shared_insert(storage.clone());
        runtime_ctx.shared_insert(owner.clone());
        extensions.insert(storage);
        extensions.insert(owner);
        extensions.insert(cleanup);
        extensions.insert(category);
    }

    #[cfg(feature = "mod-tax")]
    if !settings.runtime.is_registry_only() {
        type Tax = Arc<dyn rustok_tax_ports::TaxCalculationPort>;
        let tax = registry
            .contains("tax")
            .then(|| {
                runtime_ctx
                    .shared_get::<Option<Tax>>()
                    .or_else(|| runtime_ctx.shared_get::<Tax>().map(Some))
                    .or_else(|| extensions.get::<Option<Tax>>().cloned())
                    .or_else(|| extensions.get::<Tax>().cloned().map(Some))
                    .unwrap_or_else(|| Some(rustok_tax::in_process_tax_calculation_port()))
            })
            .flatten();
        extensions.insert(tax.clone());
        if let Some(port) = tax {
            extensions.insert(port);
        }
    }

    #[cfg(feature = "mod-cart")]
    if !settings.runtime.is_registry_only() && registry.contains("cart") {
        use rustok_cart::CartShippingRuntime;
        use rustok_fulfillment_ports::ShippingOptionReadBinding;
        let explicit = runtime_ctx
            .shared_get::<Option<ShippingOptionReadBinding>>()
            .or_else(|| {
                extensions
                    .get::<Option<ShippingOptionReadBinding>>()
                    .cloned()
            });
        let selected = runtime_ctx
            .shared_get::<ShippingOptionReadBinding>()
            .or_else(|| extensions.get::<ShippingOptionReadBinding>().cloned());
        #[cfg(feature = "mod-commerce")]
        let selected = selected.or_else(|| {
            use rustok_commerce::graphql_runtime::CommerceShippingOptionReadRuntime;
            runtime_ctx
                .shared_get::<CommerceShippingOptionReadRuntime>()
                .or_else(|| {
                    extensions
                        .get::<CommerceShippingOptionReadRuntime>()
                        .cloned()
                })
                .map(|runtime| ShippingOptionReadBinding {
                    storefront: runtime.shipping_option_read_port(),
                    admin: runtime.shipping_option_admin_read_port(),
                })
        });
        // A stale selection from an earlier host must not revive an absent
        // Fulfillment owner. A selected owner may have local or external reads.
        let selected = if registry.contains("fulfillment") {
            explicit.unwrap_or_else(|| {
                Some(selected.unwrap_or_else(|| ShippingOptionReadBinding {
                    storefront: rustok_fulfillment::in_process_shipping_option_read_port(
                        db.clone(),
                    ),
                    admin: rustok_fulfillment::in_process_shipping_option_admin_read_port(
                        db.clone(),
                    ),
                }))
            })
        } else {
            None
        };
        let region = if registry.contains("region") {
            type Region = rustok_cart::CartRegionTaxPolicyRuntime;
            runtime_ctx
                .shared_get::<Option<Region>>()
                .or_else(|| runtime_ctx.shared_get::<Region>().map(Some))
                .or_else(|| extensions.get::<Option<Region>>().cloned())
                .or_else(|| extensions.get::<Region>().cloned().map(Some))
                .unwrap_or_else(|| {
                    Some(Region::new(
                        rustok_region::read_region_tax_policy_projection_in_tx,
                    ))
                })
                .unwrap_or_default()
        } else {
            rustok_cart::CartRegionTaxPolicyRuntime::default()
        };
        extensions.insert(region.clone());
        let tax = if registry.contains("tax") {
            extensions
                .get::<Option<Arc<dyn rustok_tax_ports::TaxCalculationPort>>>()
                .cloned()
                .unwrap_or_else(|| {
                    extensions
                        .get::<Arc<dyn rustok_tax_ports::TaxCalculationPort>>()
                        .cloned()
                })
        } else {
            None
        };
        let shipping = selected
            .as_ref()
            .map(|binding| CartShippingRuntime::new(binding.storefront.clone()))
            .unwrap_or_default()
            .with_region_tax_policy(region)
            .with_locale_policy(
                runtime_ctx
                    .shared_get::<Option<ChannelTransactionLocales>>()
                    .flatten(),
            );
        let shipping = match tax {
            Some(tax) => shipping.with_tax_calculation_port(tax),
            None => shipping,
        };
        extensions.insert(selected.clone());
        if let Some(binding) = selected {
            extensions.insert(binding);
        }
        extensions.insert(shipping.clone());
        type CheckoutAdmission = Arc<dyn rustok_cart::StorefrontCheckoutAdmissionPort>;
        let checkout_admission = runtime_ctx
            .shared_get::<Option<CheckoutAdmission>>()
            .or_else(|| runtime_ctx.shared_get::<CheckoutAdmission>().map(Some))
            .or_else(|| extensions.get::<Option<CheckoutAdmission>>().cloned())
            .or_else(|| extensions.get::<CheckoutAdmission>().cloned().map(Some))
            .unwrap_or_else(|| Some(shipping.storefront_checkout_admission_port(db.clone())));
        extensions.insert(checkout_admission);
        type Promotion = Arc<dyn rustok_cart::CartPromotionPort>;
        let promotion = runtime_ctx
            .shared_get::<Option<Promotion>>()
            .or_else(|| runtime_ctx.shared_get::<Promotion>().map(Some))
            .or_else(|| extensions.get::<Option<Promotion>>().cloned())
            .or_else(|| extensions.get::<Promotion>().cloned().map(Some))
            .unwrap_or_else(|| Some(shipping.promotion_port(db.clone())));
        extensions.insert(promotion);
        type Storefront = Arc<dyn rustok_cart::CartStorefrontPort>;
        let storefront = runtime_ctx
            .shared_get::<Option<Storefront>>()
            .or_else(|| runtime_ctx.shared_get::<Storefront>().map(Some))
            .or_else(|| extensions.get::<Option<Storefront>>().cloned())
            .or_else(|| extensions.get::<Storefront>().cloned().map(Some))
            .unwrap_or_else(|| Some(shipping.storefront_port(db.clone())));
        extensions.insert(storefront.clone());
        if let Some(port) = storefront {
            extensions.insert(port);
        }
    }

    #[cfg(feature = "mod-cart")]
    if settings.runtime.is_registry_only() || !registry.contains("cart") {
        extensions.insert(None::<Arc<dyn rustok_cart::StorefrontCheckoutAdmissionPort>>);
        extensions.insert(None::<Arc<dyn rustok_cart::CartPromotionPort>>);
        extensions.insert(None::<Arc<dyn rustok_cart::CartStorefrontPort>>);
    }

    #[cfg(feature = "mod-pricing")]
    {
        use rustok_pricing::PricingChannelRuntime;
        type Active = Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>;
        let selected_slot = runtime_ctx
            .shared_get::<Option<PricingChannelRuntime>>()
            .or_else(|| runtime_ctx.shared_get::<PricingChannelRuntime>().map(Some))
            .or_else(|| extensions.get::<Option<PricingChannelRuntime>>().cloned())
            .or_else(|| extensions.get::<PricingChannelRuntime>().cloned().map(Some));
        if registry.contains("pricing") && registry.contains("channel") {
            let active_slot = runtime_ctx
                .shared_get::<Option<Active>>()
                .or_else(|| extensions.get::<Option<Active>>().cloned());
            let channel = selected_slot
                .unwrap_or_else(|| {
                    let native =
                        rustok_distribution::in_process_pricing_channel_runtime(db.clone());
                    let active = runtime_ctx
                        .shared_get::<Active>()
                        .or_else(|| extensions.get::<Active>().cloned());
                    Some(match active {
                        Some(port) => native.with_active_selection(Some(port)),
                        None => native,
                    })
                })
                .map(|runtime| match active_slot {
                    Some(active) => runtime.with_active_selection(active),
                    None => runtime,
                });
            extensions.insert(channel.clone());
            if let Some(runtime) = channel {
                extensions.insert(runtime);
            }
        } else if selected_slot.flatten().is_some() {
            return Err(Error::Message(
                "Pricing Channel provider requires both selected owners".into(),
            ));
        } else {
            extensions.insert::<Option<PricingChannelRuntime>>(None);
        }
    }

    #[cfg(feature = "mod-product")]
    if !settings.runtime.is_registry_only() && registry.contains("product") {
        use crate::services::field_definition_registry_bootstrap::{
            SelectedProductFlexSchema, select_product_flex_schema,
        };
        let local_flex_schema = extensions
            .get::<Option<SelectedProductFlexSchema>>()
            .cloned()
            .or_else(|| {
                extensions
                    .get::<SelectedProductFlexSchema>()
                    .cloned()
                    .map(Some)
            });
        let product_catalog_read_runtime = match runtime_ctx
            .shared_get::<rustok_product::ProductCatalogReadRuntime>()
            .or_else(|| {
                extensions
                    .get::<rustok_product::ProductCatalogReadRuntime>()
                    .cloned()
            }) {
            Some(runtime) => {
                let selection = local_flex_schema.or_else(|| {
                    runtime_ctx
                        .shared_get::<Option<SelectedProductFlexSchema>>()
                        .or_else(|| {
                            runtime_ctx
                                .shared_get::<SelectedProductFlexSchema>()
                                .map(Some)
                        })
                });
                if selection
                    .as_ref()
                    .is_some_and(|selected| !runtime.matches_selected_flex_schema(selected))
                {
                    return Err(Error::Message(
                        "Product runtime conflicts with selected Flex schema authority".into(),
                    ));
                }
                runtime
            }
            None => {
                let event_bus =
                    crate::services::event_bus::transactional_event_bus_from_context(&runtime_ctx);
                #[cfg(feature = "mod-pricing")]
                let product_pricing = Some(rustok_pricing::in_process_product_pricing_port(
                    Some(rustok_product::in_process_product_variant_pricing_reference_port()),
                    event_bus.clone(),
                    extensions
                        .get::<Option<rustok_pricing::PricingChannelRuntime>>()
                        .cloned()
                        .unwrap_or_else(|| {
                            extensions
                                .get::<rustok_pricing::PricingChannelRuntime>()
                                .cloned()
                        }),
                ));
                #[cfg(not(feature = "mod-pricing"))]
                let product_pricing = None;

                #[cfg(feature = "mod-inventory")]
                let product_inventory = Some(rustok_inventory::in_process_product_inventory_port(
                    rustok_inventory::InventoryProductAvailabilityRuntime::from_native_transaction(
                        rustok_product::in_process_product_variant_inventory_transaction_port(),
                    ),
                    db.clone(),
                    event_bus.clone(),
                ));
                #[cfg(not(feature = "mod-inventory"))]
                let product_inventory = None;

                let product_taxonomy = extensions
                    .get::<rustok_product::ports::SharedProductTaxonomyPort>()
                    .cloned()
                    .or_else(|| {
                        extensions
                            .get::<rustok_product::ports::ProductTaxonomyPortFactory>()
                            .map(|factory| (factory.0)(db.clone()))
                    })
                    .or_else(|| {
                        runtime_ctx.shared_get::<rustok_product::ports::SharedProductTaxonomyPort>()
                    })
                    .or_else(|| {
                        runtime_ctx
                            .shared_get::<rustok_product::ports::ProductTaxonomyPortFactory>()
                            .map(|factory| (factory.0)(db.clone()))
                    })
                    .unwrap_or_else(|| {
                        rustok_distribution::in_process_product_taxonomy_port_with_cleanup(
                            db.clone(),
                            extensions
                                .get::<rustok_taxonomy::SharedTaxonomyCategoryDeleteCleanupPort>()
                                .cloned(),
                        )
                    });
                runtime_ctx.shared_insert(product_taxonomy.clone());
                extensions.insert(product_taxonomy.clone());
                let product_taxonomy = Some(product_taxonomy);
                let flex_schema = select_product_flex_schema(
                    &runtime_ctx,
                    &event_bus,
                    Some(registry),
                    local_flex_schema,
                )?;
                extensions.insert(flex_schema.clone());

                rustok_product::ProductCatalogReadRuntime::in_process_with_flex_schema(
                    db.clone(),
                    event_bus,
                    product_pricing,
                    product_inventory,
                    product_taxonomy,
                    flex_schema,
                )
            }
        };
        runtime_ctx.shared_insert(product_catalog_read_runtime.clone());
        extensions.insert(product_catalog_read_runtime);
    }
    const CHANNEL_STOCK_ENV: &str = "RUSTOK_CHANNEL_STOCK_INDEX_SCOPES_JSON";
    match std::env::var(CHANNEL_STOCK_ENV) {
        Err(std::env::VarError::NotPresent) => {}
        #[cfg(feature = "mod-inventory")]
        Ok(raw) => rustok_distribution::inventory_index::configure_channel_stock_events(
            &mut extensions, &db, &raw,
        ).map_err(|_| Error::BadRequest(format!(
            "{CHANNEL_STOCK_ENV} requires valid channel scopes and selected PostgreSQL Inventory"
        )))?,
        #[cfg(not(feature = "mod-inventory"))]
        Ok(_) => return Err(Error::BadRequest(format!("{CHANNEL_STOCK_ENV} requires mod-inventory"))),
        Err(_) => return Err(Error::BadRequest(format!("{CHANNEL_STOCK_ENV} must be UTF-8 JSON"))),
    }

    // Tenant is a core owner. Publish the exact selected storefront pair;
    // the same native service supplies both authorities in the default host.
    type TenantBinding = rustok_tenant::TenantStorefrontReadBinding;
    type TenantLocales = Arc<dyn rustok_tenant::TenantLocalePolicyPort>;
    let tenant_native = Arc::new(rustok_tenant::TenantService::with_event_bus(
        db.clone(),
        crate::services::event_bus::transactional_event_bus_from_context(&runtime_ctx),
    ));
    let selected_tenant = runtime_ctx
        .shared_get::<Option<TenantBinding>>()
        .or_else(|| runtime_ctx.shared_get::<TenantBinding>().map(Some))
        .or_else(|| extensions.get::<Option<TenantBinding>>().cloned())
        .or_else(|| extensions.get::<TenantBinding>().cloned().map(Some))
        .unwrap_or_else(|| {
            let locales = runtime_ctx
                .shared_get::<TenantLocales>()
                .or_else(|| extensions.get::<TenantLocales>().cloned())
                .unwrap_or_else(|| tenant_native.clone());
            registry
                .contains("tenant")
                .then(|| TenantBinding::new(tenant_native.clone(), locales))
        });
    // A withdrawn storefront pair does not withdraw general language reads.
    // The explicit general override, including None, applies to both middleware
    // and application adapters.
    let selected_locales = runtime_ctx
        .shared_get::<Option<TenantLocales>>()
        .or_else(|| extensions.get::<Option<TenantLocales>>().cloned())
        .unwrap_or_else(|| {
            selected_tenant
                .as_ref()
                .map(|binding| binding.locales.clone())
                .or_else(|| runtime_ctx.shared_get::<TenantLocales>())
                .or_else(|| extensions.get::<TenantLocales>().cloned())
                .or(Some(tenant_native))
        });
    runtime_ctx.shared_insert(selected_locales.clone());
    extensions.insert(selected_locales.clone());
    if let Some(provider) = &selected_locales {
        runtime_ctx.shared_insert(provider.clone());
        extensions.insert(provider.clone());
    }
    let locale_policies = rustok_tenant::application_locale_policy_port(selected_locales);
    runtime_ctx.shared_insert(locale_policies.clone());
    extensions.insert(locale_policies.clone());
    type ChannelLocales = rustok_channel_ports::SharedChannelLocalePolicyPort;
    let selected_channel_locales = if registry.contains("channel") {
        runtime_ctx
            .shared_get::<Option<ChannelLocales>>()
            .or_else(|| extensions.get::<Option<ChannelLocales>>().cloned())
            .or_else(|| runtime_ctx.shared_get::<ChannelLocales>().map(Some))
            .or_else(|| extensions.get::<ChannelLocales>().cloned().map(Some))
            .unwrap_or_else(|| {
                Some(
                    rustok_channel::locale_policy::in_process_channel_locale_policy_port(
                        db.clone(),
                        runtime_ctx.shared_get(),
                    ),
                )
            })
    } else {
        None
    };
    runtime_ctx.shared_insert(selected_channel_locales.clone());
    extensions.insert(selected_channel_locales);
    extensions.insert(selected_tenant.clone());
    if let Some(binding) = selected_tenant {
        extensions.insert(binding);
    }
    // Bind authoritative Social Graph reads before any Profiles reader is
    // captured by a worker or by the serving host. Explicit deployment and
    // registered bindings take precedence over the embedded owner service.
    #[cfg(feature = "mod-social_graph")]
    {
        use rustok_social_graph_ports::SocialGraphPrivacyRuntime;
        let selected = runtime_ctx
            .shared_get::<SocialGraphPrivacyRuntime>()
            .or_else(|| extensions.get::<SocialGraphPrivacyRuntime>().cloned());
        if registry.contains("social_graph") {
            let runtime = selected.unwrap_or_else(|| {
                SocialGraphPrivacyRuntime::new(
                    rustok_social_graph::in_process_social_graph_privacy_port(db.clone()),
                )
            });
            extensions.insert(runtime);
        } else if selected.is_some() {
            return Err(Error::Message(
                "Social Graph privacy provider requires the selected owner".into(),
            ));
        }
    }
    #[cfg(feature = "mod-profiles")]
    {
        use rustok_profiles::ProfileTaxonomyRuntime;
        let selected = runtime_ctx
            .shared_get::<ProfileTaxonomyRuntime>()
            .or_else(|| extensions.get::<ProfileTaxonomyRuntime>().cloned());
        if registry.contains("taxonomy") {
            let runtime = selected.unwrap_or_else(|| {
                rustok_distribution::in_process_profiles_taxonomy_runtime(db.clone())
            });
            extensions.insert(runtime);
        } else if selected.is_some() {
            return Err(Error::Message(
                "Taxonomy tags provider requires the selected owner".into(),
            ));
        }
    }
    // Search listeners, workers and the serving host must capture the same
    // deployment-selected Profiles reader from this extension generation.
    #[cfg(feature = "mod-profiles")]
    if registry.contains("profiles") {
        let graph = extensions
            .get::<rustok_social_graph_ports::SocialGraphPrivacyRuntime>()
            .cloned();
        let reader: Arc<dyn rustok_profiles::ProfileSummaryReader> = Arc::new(
            rustok_profiles::ProfilePresentationService::new(db.clone())
                .with_social_graph_runtime(graph)
                .with_taxonomy_runtime(
                    extensions
                        .get::<rustok_profiles::ProfileTaxonomyRuntime>()
                        .cloned(),
                ),
        );
        extensions.insert(reader);
    }
    // Bind mention admission only when both owners are present in this distribution.
    #[cfg(all(feature = "mod-forum", feature = "mod-profiles"))]
    {
        use rustok_forum::SharedForumMentionReader;
        let selected = runtime_ctx
            .shared_get::<SharedForumMentionReader>()
            .or_else(|| extensions.get::<SharedForumMentionReader>().cloned());
        if registry.contains("forum") && registry.contains("profiles") {
            let reader = selected.unwrap_or_else(|| {
                rustok_distribution::in_process_forum_profiles_mention_reader(db.clone())
            });
            extensions.insert(reader);
        } else if selected.is_some() {
            return Err(Error::Message(
                "Forum mention provider requires the selected Forum and Profiles owners".into(),
            ));
        }
    }
    // Finalize the selected Media presentation port before any capability factory,
    // event listener, scheduler, or API captures this extension generation.
    if registry.contains("media") {
        crate::services::profile_media_public_image_runtime::register_profile_media_public_image_provider(
            &runtime_ctx,
            &mut extensions,
        );
    }
    #[cfg(all(feature = "mod-taxonomy", feature = "mod-media"))]
    install_category_media_retention_binding(&runtime_ctx, registry, &mut extensions)?;
    // Install before host capabilities snapshot extensions (including source factories).
    #[cfg(all(feature = "mod-forum", feature = "mod-taxonomy"))]
    super::forum_taxonomy::register(&mut extensions, registry, db.clone());

    extensions.insert(
        crate::services::worker_service_context::materialize_worker_service_context(
            &runtime_ctx,
            &auth_config,
        )?,
    );

    // Static/native tenant settings are owned by rustok-modules. Consumers receive
    // only the owner port through the neutral runtime extension registry.
    let static_settings_reader = std::sync::Arc::new(
        rustok_modules::DatabaseStaticModuleSettingsReader::new(db.clone()),
    );
    // Read authority can be selected independently of the native transactional
    // settings participant. Explicit withdrawal does not revive the local read.
    type SettingsRead = rustok_api::SharedStaticModuleSettingsReader;
    let selected_settings = runtime_ctx
        .shared_get::<Option<SettingsRead>>()
        .or_else(|| runtime_ctx.shared_get::<SettingsRead>().map(Some))
        .or_else(|| extensions.get::<Option<SettingsRead>>().cloned())
        .or_else(|| extensions.get::<SettingsRead>().cloned().map(Some))
        .unwrap_or_else(|| {
            Some(rustok_api::SharedStaticModuleSettingsReader(
                static_settings_reader.clone(),
            ))
        });
    extensions.insert(selected_settings.clone());
    if let Some(reader) = selected_settings {
        extensions.insert(reader);
    }
    type SettingsTx = rustok_api::SharedStaticModuleSettingsTransactionReader;
    let selected_settings_tx = runtime_ctx
        .shared_get::<Option<SettingsTx>>()
        .or_else(|| runtime_ctx.shared_get::<SettingsTx>().map(Some))
        .or_else(|| extensions.get::<Option<SettingsTx>>().cloned())
        .or_else(|| extensions.get::<SettingsTx>().cloned().map(Some))
        .unwrap_or_else(|| {
            Some(rustok_api::SharedStaticModuleSettingsTransactionReader(
                static_settings_reader,
            ))
        });
    extensions.insert(selected_settings_tx.clone());
    if let Some(reader) = selected_settings_tx {
        extensions.insert(reader);
    }

    #[cfg(feature = "mod-ai")]
    {
        if !extensions.contains::<rustok_api::module_policy::SharedActiveModuleCompositionReader>()
        {
            extensions
                .insert(rustok_modules::DatabaseActiveModuleCompositionReader::shared(db.clone()));
        }
    }
    // RBAC is a core authority owner. Its public background reader must
    // exist independently of any particular consumer, including AI.
    if !extensions.contains::<rustok_api::tenant_rbac::SharedPersistedUserAuthorityReader>() {
        extensions.insert(rustok_rbac::DatabasePersistedUserAuthorityReader::shared(
            db.clone(),
        ));
    }

    // Canonical route resolution is owned by content orchestration, which
    // dispatches to Blog and Forum owner tables. SEO receives the port here.
    #[cfg(all(
        feature = "mod-content",
        any(feature = "mod-blog", feature = "mod-forum")
    ))]
    extensions.insert(rustok_content::SharedCanonicalRouteResolver(Arc::new(
        rustok_content_orchestration::OwnerCanonicalRouteResolver::new(db.clone()),
    )));

    #[cfg(all(feature = "mod-seo", feature = "mod-media"))]
    if registry.contains("seo") && registry.contains("media") {
        let selected = extensions
            .get::<rustok_media::MediaAssetPorts>()
            .map(|ports| ports.read())
            .or_else(|| {
                extensions
                    .get::<Arc<dyn rustok_media::MediaAssetReadPort>>()
                    .cloned()
            })
            .or_else(|| {
                runtime_ctx
                    .shared_get::<rustok_media::MediaAssetPorts>()
                    .map(|ports| ports.read())
            })
            .or_else(|| runtime_ctx.shared_get::<Arc<dyn rustok_media::MediaAssetReadPort>>());
        let provider = selected.or_else(|| {
            if has_selected_media_asset_authority(&runtime_ctx, &extensions) {
                return None;
            }
            runtime_ctx
                .shared_get::<rustok_storage::StorageRuntime>()
                .map(|storage| {
                    let provider: Arc<dyn rustok_media::MediaAssetReadPort> =
                        Arc::new(rustok_media::MediaService::new(db.clone(), storage));
                    provider
                })
        });
        if let Some(provider) = provider {
            extensions.insert(rustok_seo::SeoMediaAssetReadProvider::new(provider));
        }
    }

    #[cfg(feature = "mod-media")]
    if registry.contains("media") {
        install_selected_media_translation_target(&runtime_ctx, &mut extensions)?;
    }

    #[cfg(feature = "mod-taxonomy")]
    if registry.contains("taxonomy") {
        let owner_registry = extensions
            .get::<rustok_taxonomy::TaxonomyModuleTermTranslationOwnerRegistry>()
            .cloned()
            .unwrap_or_default();
        #[cfg(feature = "mod-blog")]
        let owner_registry = {
            let mut owner_registry = owner_registry;
            if registry.contains("blog") {
                rustok_content_orchestration::register_blog_translation_owner(
                    &mut owner_registry,
                    db.clone(),
                    crate::services::event_bus::transactional_event_bus_from_context(&runtime_ctx),
                )
                .map_err(|error| {
                    Error::Message(format!(
                        "Blog Taxonomy translation owner registration failed: {error}"
                    ))
                })?;
            }
            owner_registry
        };
        let tag_search_sources = if registry.contains("search")
            && db.get_database_backend() == sea_orm::DbBackend::Postgres
        {
            rustok_search::projection_source::search_projection_source_registry_from_extensions(
                &extensions,
            )
            .into_iter()
            .flat_map(|sources| {
                sources
                    .source_modules()
                    .iter()
                    .filter_map(|slug| sources.build(slug, db.clone()))
                    .collect::<Vec<_>>()
            })
            .filter(|source| source.tag_reindex_target().is_some())
            .collect()
        } else {
            Vec::new()
        };
        let provider = rustok_taxonomy::TaxonomyTranslationTargetProvider::with_owner_registry(
            Arc::new(
                rustok_taxonomy::TaxonomyService::with_event_bus(
                    db.clone(),
                    crate::services::event_bus::transactional_event_bus_from_context(&runtime_ctx),
                )
                .with_tag_search_sources(tag_search_sources),
            ),
            owner_registry,
        );
        rustok_translation_targets::register_translation_target_provider(&mut extensions, provider)
            .map_err(|error| {
                Error::Message(format!(
                    "Taxonomy translation target provider registration failed: {error}"
                ))
            })?;
    }

    #[cfg(feature = "mod-blog")]
    if registry.contains("blog") {
        blog_public_comments_snapshot::register(&mut extensions, &runtime_ctx);
    }

    #[cfg(feature = "mod-product")]
    if registry.contains("product") && !settings.runtime.is_registry_only() {
        install_selected_product_owner_extensions(&runtime_ctx, &mut extensions)?;
    }

    if registry.contains("channel") {
        rustok_channel::translation_target::register_channel_translation_target_provider(
            &mut extensions,
            rustok_channel::ChannelService::for_mutation(db.clone(), runtime_ctx.shared_get()),
        )
        .map_err(|error| {
            Error::Message(format!(
                "Channel translation target provider registration failed: {error}"
            ))
        })?;
    }

    #[cfg(feature = "mod-translation")]
    if registry.contains("modules") {
        let provider =
            crate::static_settings_translation_target::StaticSettingsTranslationTargetProvider::new(
                db.clone(),
            );
        rustok_translation_targets::register_translation_target_provider(&mut extensions, provider)
            .map_err(|error| {
                Error::Message(format!(
                    "Static Settings translation target provider registration failed: {error}"
                ))
            })?;
    }

    #[cfg(feature = "mod-fulfillment")]
    if registry.contains("fulfillment") {
        let fulfillment_registry = runtime_ctx
            .shared_get::<rustok_fulfillment::providers::FulfillmentProviderRegistry>()
            .unwrap_or_else(|| {
                let registry = rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider();
                runtime_ctx.shared_insert(registry.clone());
                registry
            });
        extensions.insert(fulfillment_registry);
    }

    #[cfg(feature = "mod-commerce")]
    {
        let selected = select_paid_order_label_recovery(&runtime_ctx, registry, &extensions);
        // Publish one selection into the activated extensions. Both the event
        // listener and sweep worker consume this exact Arc; no server-local
        // native fallback is constructed at worker startup.
        extensions.insert(selected);
        let admission = select_paid_order_admission(&runtime_ctx, registry, &extensions);
        extensions.insert(admission);
    }

    #[cfg(feature = "commerce-marketplace-financial")]
    {
        let financial_runtime =
            crate::services::commerce_provider_runtime::ensure_marketplace_financial_runtime(
                &runtime_ctx,
            );
        extensions.insert(financial_runtime.clone());

        #[cfg(feature = "mod-payment")]
        {
            let observers = runtime_ctx
                .shared_get::<rustok_payment_ports::PaymentProviderEventObservers>()
                .unwrap_or_else(|| {
                    let observers = financial_runtime.payment_provider_event_observers(db.clone());
                    runtime_ctx.shared_insert(observers.clone());
                    observers
                });
            extensions.insert(observers);
        }
    }

    let auth_admin_provider = Arc::new(
        crate::services::auth_admin_mutation_provider::ServerAuthAdminMutationProvider::attached(
            &runtime_ctx,
            auth_config.clone(),
        )
        .with_invite_module_registry(registry.clone()),
    );
    extensions.insert(rustok_rbac::graphql::RbacMutationAuthorityHandle(
        auth_admin_provider.clone(),
    ));
    super::rbac_native_permission::install(
        &mut extensions,
        db.clone(),
        registry.clone(),
        auth_admin_provider.clone(),
    );
    extensions.insert(rustok_auth::AuthAdminCredentialResolverHandle(
        auth_admin_provider.clone(),
    ));
    // The host-only artifact adapter reuses the exact same credential fences.
    extensions.insert(auth_admin_provider.clone());
    let oauth_admin_provider = Arc::new(
        crate::services::oauth_admin_guard::GuardedOAuthAdminProvider::new(
            db.clone(),
            auth_admin_provider.clone(),
        ),
    );
    extensions.insert(OAuthAdminRuntime::new(oauth_admin_provider));
    let user_admin_provider = Arc::new(
        crate::services::user_admin_guard::GuardedUserAdminMutationProvider::new(
            auth_admin_provider,
        ),
    );
    extensions.insert(UserAdminMutationRuntime::new(user_admin_provider));
    let auth_lifecycle_provider = Arc::new(
        crate::services::auth_lifecycle_provider::ServerAuthLifecycleProvider::attached(
            &runtime_ctx,
            auth_config,
        ),
    );
    extensions.insert(AuthLifecycleRuntime::new(auth_lifecycle_provider.clone()));
    extensions.insert(AuthUserBackfillRuntime::new(auth_lifecycle_provider));
    #[cfg(feature = "mcp-host")]
    {
        let mcp = crate::services::mcp_host::compose(&runtime_ctx, registry)?;
        extensions.insert(McpManagementRuntime::new(mcp.clone()));
        extensions.insert(mcp);
    }

    #[cfg(all(feature = "mod-notifications", feature = "mod-profiles"))]
    if let Some(policy) = crate::services::notification_recipient_policy::ServerNotificationRecipientPolicy::compose_for_selected_owners(
        db.clone(),
        registry,
        &extensions,
    ) {
        extensions.insert(policy);
    }

    #[cfg(feature = "mod-forum")]
    install_selected_forum_facts(&runtime_ctx, registry, &mut extensions)?;

    #[cfg(feature = "mod-reactions")]
    {
        if rustok_reactions::api::reaction_subject_registry_from_extensions(&extensions).is_none() {
            return Err(Error::Message(
                "Reactions feature is selected but ReactionsModule is missing from ModuleRegistry"
                    .to_string(),
            ));
        }
        let host =
            extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
        rustok_reactions::api::materialize_reaction_subject_registry(&mut extensions, &host)
            .map_err(|error| {
                Error::Message(format!(
                    "reaction subject provider materialization failed: {error}"
                ))
            })?;
    }

    #[cfg(feature = "mod-moderation")]
    {
        if !registry.contains("moderation") {
            return Err(Error::Message(
                "Moderation feature is selected but ModerationModule is missing from ModuleRegistry"
                    .to_string(),
            ));
        }
        // Forum moderation factories need the boot-owned event transport before
        // the final host capability snapshot is published.
        let host = extensions.apply_to_host_runtime(
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(
                crate::services::event_bus::transactional_event_bus_from_context(&runtime_ctx),
            ),
        );
        rustok_moderation::materialize_moderation_subject_adapter_registry(&mut extensions, &host)
            .map_err(|error| {
                Error::Message(format!(
                    "moderation subject adapter materialization failed: {error}"
                ))
            })?;
    }

    // Selected native modules declare their own Translation providers. No
    // module-specific branches are needed to build this capability snapshot.
    {
        let translation_host = extensions.apply_to_host_runtime(
            rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(
                crate::services::event_bus::transactional_event_bus_from_context(&runtime_ctx),
            ),
        );
        rustok_translation_targets::materialize_native_translation_target_factories(
            &mut extensions,
            &translation_host,
        )
        .map_err(|error| {
            Error::Message(format!(
                "Translation target materialization failed: {error}"
            ))
        })?;
    }

    #[cfg(feature = "mod-notifications")]
    install_selected_notification_sources(&db, registry, &mut extensions)?;

    Ok(extensions)
}

pub fn build_module_event_dispatcher(
    registry: &ModuleRegistry,
    bus: EventBus,
    db: DatabaseConnection,
    extensions: &ModuleRuntimeExtensions,
) -> EventDispatcher {
    let listener_ctx = ModuleEventListenerContext { db, extensions };
    let handlers = registry.build_event_listeners(&listener_ctx);
    tracing::debug!(
        handlers_count = handlers.len(),
        "Building module event dispatcher"
    );
    let mut dispatcher = EventDispatcher::with_config(
        bus,
        DispatcherConfig {
            retry_count: 3,
            retry_delay_ms: 500,
            ..DispatcherConfig::default()
        },
    );

    for handler in handlers {
        dispatcher.register_boxed(handler);
    }

    dispatcher
}

#[cfg(feature = "mod-product")]
fn spawn_product_media_release_worker_if_enabled(ctx: &ServerRuntimeContext) -> Result<()> {
    use crate::services::product_media_release_worker::{
        ProductMediaReleaseWorkerHandle, spawn_product_media_release_worker,
    };
    struct ProductMediaReleaseWorkerReservation;
    start_recovery_worker(
        ctx,
        "Product Media release worker",
        ProductMediaReleaseWorkerReservation,
        ProductMediaReleaseWorkerHandle::is_finished,
        |stop_rx| Some(spawn_product_media_release_worker(ctx.clone(), stop_rx)),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        build_module_event_dispatcher, build_shared_runtime_extensions,
        build_shared_runtime_extensions_with_host_providers,
    };
    use crate::common::settings::RustokSettings;
    use rustok_core::{EventBus, ModuleRegistry};
    use rustok_index::IndexModule;
    use rustok_search::SearchModule;

    #[tokio::test]
    async fn channel_transaction_locale_binding_preserves_selected_and_withdrawn_port() {
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_channel_ports::SharedChannelLocalePolicyTransactionPort;
        use std::sync::Arc;
        type Binding = SharedChannelLocalePolicyTransactionPort<sea_orm::DatabaseTransaction>;

        let registry = ModuleRegistry::new().register(rustok_channel::ChannelModule);
        let settings = RustokSettings::default();
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let make_context = || ServerRuntimeContext::new(db.clone(), settings.clone());
        let compose = |ctx: ServerRuntimeContext, registry: &ModuleRegistry| {
            build_shared_runtime_extensions_with_host_providers(
                registry,
                &settings,
                ctx,
                crate::auth::test_auth_config("channel-transaction-binding-test".into()),
            )
            .unwrap()
        };

        let ctx = make_context();
        let extensions = compose(ctx.clone(), &registry);
        let runtime = ctx.shared_get::<Option<Binding>>().flatten().unwrap();
        assert!(Arc::ptr_eq(
            &runtime,
            extensions
                .get::<Option<Binding>>()
                .unwrap()
                .as_ref()
                .unwrap()
        ));

        let ctx = make_context();
        let selected =
            rustok_channel::locale_policy::in_process_channel_locale_policy_transaction_port();
        ctx.shared_insert(Some(selected.clone()));
        let extensions = compose(ctx.clone(), &registry);
        assert!(Arc::ptr_eq(
            &selected,
            extensions
                .get::<Option<Binding>>()
                .unwrap()
                .as_ref()
                .unwrap()
        ));

        let ctx = make_context();
        ctx.shared_insert(selected);
        ctx.shared_insert(None::<Binding>);
        let extensions = compose(ctx.clone(), &registry);
        assert!(extensions.get::<Option<Binding>>().unwrap().is_none());
        assert!(ctx.shared_get::<Option<Binding>>().unwrap().is_none());

        let ctx = make_context();
        let extensions = compose(ctx, &ModuleRegistry::new());
        assert!(extensions.get::<Option<Binding>>().unwrap().is_none());
    }

    #[tokio::test]
    async fn configured_recovery_binding_is_off_by_default_and_rejects_missing_owner() {
        use crate::common::settings::RuntimeHostMode;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_auth::recovery_email::RecoveryEmailListenerBinding;
        use rustok_core::ModuleRuntimeExtensions;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let config = crate::auth::test_auth_config("recovery-composition-test".to_string());
        let registry = ModuleRegistry::new();
        for mode in [
            RuntimeHostMode::Full,
            RuntimeHostMode::Api,
            RuntimeHostMode::Worker,
            RuntimeHostMode::AdminSsr,
            RuntimeHostMode::StorefrontSsr,
            RuntimeHostMode::RegistryOnly,
        ] {
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = mode;
            let ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
            let mut extensions = ModuleRuntimeExtensions::default();
            super::install_configured_recovery_email_binding(
                &ctx,
                &registry,
                &mut extensions,
                &config,
            )
            .unwrap();
            assert!(extensions.get::<RecoveryEmailListenerBinding>().is_none());

            settings.email.durable_auth_recovery_enabled = true;
            let ctx = ServerRuntimeContext::new(db.clone(), settings);
            let result = super::install_configured_recovery_email_binding(
                &ctx,
                &registry,
                &mut extensions,
                &config,
            );
            if mode == RuntimeHostMode::RegistryOnly {
                result.unwrap();
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .to_string()
                        .contains("requires the Auth module")
                );
            }
            assert!(extensions.get::<RecoveryEmailListenerBinding>().is_none());
        }
    }

    #[test]
    fn configured_api_rejects_missing_recovery_binding_before_publication() {
        use crate::common::settings::RuntimeHostMode;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_core::ModuleRuntimeExtensions;
        let mut settings = RustokSettings::default();
        settings.email.durable_auth_recovery_enabled = true;
        settings.runtime.host_mode = RuntimeHostMode::Api;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let registry = ModuleRegistry::new().register(rustok_auth::AuthModule);
        let error = super::spawn_module_event_dispatcher(
            &ctx,
            &registry,
            std::sync::Arc::new(ModuleRuntimeExtensions::default()),
        )
        .expect_err("configured durable recovery cannot silently select legacy");
        assert!(error.to_string().contains("binding is missing"));
        assert!(!ctx.shared_contains::<crate::services::email::DurableRecoveryEmailAdmission>());
        assert!(!ctx.shared_contains::<std::sync::Arc<ModuleRuntimeExtensions>>());
    }

    #[test]
    fn unconfigured_api_and_registry_only_reject_injected_recovery_binding() {
        use crate::common::settings::RuntimeHostMode;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_core::ModuleRuntimeExtensions;
        for (mode, enabled) in [
            (RuntimeHostMode::Api, false),
            (RuntimeHostMode::RegistryOnly, true),
        ] {
            let mut settings = RustokSettings::default();
            settings.email.durable_auth_recovery_enabled = enabled;
            settings.runtime.host_mode = mode;
            let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
            let registry = ModuleRegistry::new().register(rustok_auth::AuthModule);
            let mut extensions = ModuleRuntimeExtensions::default();
            extensions.insert(crate::services::email::recovery_email_listener_binding(
                &ctx,
                crate::auth::test_auth_config("unauthorized-recovery-binding-test".into()),
            ));
            let error = super::spawn_module_event_dispatcher(
                &ctx,
                &registry,
                std::sync::Arc::new(extensions),
            )
            .expect_err("a binding cannot override the deployment setting");
            assert!(
                error
                    .to_string()
                    .contains("not authorized by deployment settings")
            );
            assert!(
                !ctx.shared_contains::<crate::services::email::DurableRecoveryEmailAdmission>()
            );
            assert!(!ctx.shared_contains::<std::sync::Arc<ModuleRuntimeExtensions>>());
        }
    }

    #[tokio::test]
    async fn recovery_email_runtime_selection_refuses_sqlite_even_with_outbox() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = crate::services::event_bus::outbox_test_context(db, RustokSettings::default());
        let error = super::validate_recovery_email_admission_prerequisites(&ctx)
            .expect_err("source fixtures must not admit a production runtime");
        assert!(error.to_string().contains("requires PostgreSQL"));
    }

    #[cfg(all(feature = "mod-taxonomy", feature = "mod-media"))]
    #[tokio::test]
    async fn category_media_binding_registers_exactly_one_listener_and_refuses_mismatched_pair() {
        use rustok_core::{ModuleEventListenerContext, ModuleRuntimeExtensions};
        use rustok_distribution::TaxonomyCategoryMediaRuntime;
        use rustok_media::{
            MediaAssetPorts, MediaPublicImageProvider, MediaPublicImageService, MediaService,
        };
        use rustok_storage::{LocalStorageConfig, StorageRuntime};
        use std::sync::Arc;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let storage = StorageRuntime::local(&LocalStorageConfig {
            base_dir: directory.path().display().to_string(),
            base_url: String::new(),
            fsync: false,
        })
        .unwrap();
        let public = MediaPublicImageProvider::new(Arc::new(MediaPublicImageService::new(
            db.clone(),
            storage.clone(),
        )));
        let assets = MediaAssetPorts::new(Arc::new(MediaService::new(db.clone(), storage.clone())));
        let other = MediaAssetPorts::new(Arc::new(MediaService::new(db.clone(), storage)));
        let binding = TaxonomyCategoryMediaRuntime::new(public.clone(), assets.clone());
        let registry = ModuleRegistry::new()
            .register(rustok_taxonomy::TaxonomyModule)
            .register(rustok_media::MediaModule);
        let mut extensions = ModuleRuntimeExtensions::default();
        let listener_count = |extensions: &ModuleRuntimeExtensions| {
            registry
                .build_event_listeners(&ModuleEventListenerContext {
                    db: db.clone(),
                    extensions,
                })
                .iter()
                .filter(|handler| handler.name() == "taxonomy_category_media_release")
                .count()
        };
        assert_eq!(listener_count(&extensions), 0);
        assert!(
            binding
                .register_selected(&mut extensions, &public, &other)
                .is_err()
        );
        assert_eq!(listener_count(&extensions), 0);
        binding
            .register_selected(&mut extensions, &public, &assets)
            .unwrap();
        assert_eq!(listener_count(&extensions), 1);
        assert!(
            binding
                .register_selected(&mut extensions, &public, &assets)
                .is_err()
        );
        assert_eq!(listener_count(&extensions), 1);
        let published = extensions.get::<TaxonomyCategoryMediaRuntime>().unwrap();
        assert!(published.same_binding(&binding));
        assert!(!published.same_binding(&TaxonomyCategoryMediaRuntime::new(public, assets)));
    }

    #[tokio::test]
    async fn build_module_event_dispatcher_collects_registry_owned_handlers() {
        let registry = ModuleRegistry::new()
            .register(IndexModule)
            .register(SearchModule);
        #[cfg(feature = "mod-workflow")]
        let registry = registry.register(rustok_workflow::WorkflowModule);
        let settings = RustokSettings::default();
        let extensions = build_shared_runtime_extensions(&registry, &settings)
            .expect("runtime extensions should initialize");

        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        let dispatcher =
            build_module_event_dispatcher(&registry, EventBus::default(), db, extensions.as_ref());

        let expected = usize::from(cfg!(feature = "mod-workflow"));
        assert_eq!(dispatcher.handler_count(), expected);
    }

    #[cfg(feature = "mod-profiles")]
    #[tokio::test]
    async fn profiles_summary_reader_matches_selected_distribution() {
        use rustok_profiles::{ProfileSummaryReader, ProfilesModule};
        use rustok_social_graph::{SocialGraphModule, SocialGraphService};
        use rustok_social_graph_ports::SocialGraphPrivacyRuntime;
        use std::sync::Arc;

        let settings = RustokSettings::default();
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        for (selected, graph_selected, explicit_provider) in [
            (false, false, false),
            (true, false, false),
            (true, true, false),
            (true, true, true),
            (false, false, true),
        ] {
            let mut registry = ModuleRegistry::new();
            if selected {
                registry = registry.register(ProfilesModule::new());
            }
            if graph_selected {
                registry = registry.register(SocialGraphModule::new());
            }
            let runtime_ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
                db.clone(),
                settings.clone(),
            );
            let supplied = explicit_provider.then(|| {
                SocialGraphPrivacyRuntime::new(Arc::new(SocialGraphService::new(db.clone())))
            });
            if let Some(graph) = supplied.clone() {
                runtime_ctx.shared_insert(graph);
            }
            let result = build_shared_runtime_extensions_with_host_providers(
                &registry,
                &settings,
                runtime_ctx,
                crate::auth::test_auth_config(
                    "test-secret-key-for-unit-tests-only-32bytes!".to_string(),
                ),
            );
            if explicit_provider && !graph_selected {
                assert!(
                    result
                        .err()
                        .expect("provider must not exist without its owner")
                        .to_string()
                        .contains("requires the selected owner")
                );
                continue;
            }
            let extensions = result.expect("host runtime extensions should initialize");
            let from_extensions = extensions.get::<Arc<dyn ProfileSummaryReader>>();
            let host =
                extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
            let in_host = host.shared_get::<Arc<dyn ProfileSummaryReader>>();
            let graph_in_host = host.shared_get::<SocialGraphPrivacyRuntime>();
            assert_eq!(graph_in_host.is_some(), graph_selected);
            if let Some(supplied) = supplied {
                assert!(
                    std::ptr::eq(supplied.port(), graph_in_host.as_ref().unwrap().port()),
                    "explicit deployment provider must win"
                );
            }
            if selected {
                assert!(Arc::ptr_eq(
                    from_extensions.expect("selected Profiles must publish a reader"),
                    &in_host.expect("host must propagate the registered reader"),
                ));
            } else {
                assert!(from_extensions.is_none());
                assert!(in_host.is_none());
            }
        }
    }

    #[tokio::test]
    async fn static_settings_read_and_transaction_selection_are_independent() {
        type Read = rustok_api::SharedStaticModuleSettingsReader;
        type Tx = rustok_api::SharedStaticModuleSettingsTransactionReader;
        let settings = RustokSettings::default();
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        for (withdraw_read, withdraw_tx) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let runtime = crate::services::server_runtime_context::ServerRuntimeContext::new(
                db.clone(),
                settings.clone(),
            );
            let selected = std::sync::Arc::new(
                rustok_modules::DatabaseStaticModuleSettingsReader::new(db.clone()),
            );
            let read = rustok_api::SharedStaticModuleSettingsReader(selected.clone());
            let tx = rustok_api::SharedStaticModuleSettingsTransactionReader(selected);
            runtime.shared_insert(read.clone());
            runtime.shared_insert(tx.clone());
            if withdraw_read {
                runtime.shared_insert::<Option<Read>>(None);
            }
            if withdraw_tx {
                runtime.shared_insert::<Option<Tx>>(None);
            }
            let extensions = build_shared_runtime_extensions_with_host_providers(
                &ModuleRegistry::new(),
                &settings,
                runtime,
                crate::auth::test_auth_config(
                    "test-secret-key-for-unit-tests-only-32bytes!".into(),
                ),
            )
            .unwrap();
            let host =
                extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
            let selected_read = host.shared_get::<Option<Read>>().unwrap();
            let selected_tx = host.shared_get::<Option<Tx>>().unwrap();
            assert_eq!(selected_read.is_none(), withdraw_read);
            assert_eq!(selected_tx.is_none(), withdraw_tx);
            if let Some(bound) = selected_read {
                assert!(std::sync::Arc::ptr_eq(&bound.0, &read.0));
            }
            if let Some(bound) = selected_tx {
                assert!(std::sync::Arc::ptr_eq(&bound.0, &tx.0));
            }
        }
    }

    #[cfg(feature = "mod-pricing")]
    #[tokio::test]
    async fn pricing_channel_provider_matches_selected_distribution() {
        use rustok_pricing::PricingChannelRuntime;
        use std::sync::Arc;
        let settings = RustokSettings::default();
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        type Active = Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>;
        type Routes = Arc<dyn rustok_channel_ports::ChannelShopRoutesReadPort>;
        for (pricing, channel, explicit, withdrawn) in [
            (true, true, false, false),
            (true, true, true, false),
            (true, false, false, false),
            (false, true, false, false),
            (true, false, true, false),
            (true, true, true, true),
        ] {
            let mut registry = ModuleRegistry::new();
            if pricing {
                registry = registry.register(rustok_pricing::PricingModule::new());
            }
            if channel {
                registry = registry.register(rustok_channel::ChannelModule);
            }
            let runtime = crate::services::server_runtime_context::ServerRuntimeContext::new(
                db.clone(),
                settings.clone(),
            );
            let supplied = explicit
                .then(|| rustok_distribution::in_process_pricing_channel_runtime(db.clone()));
            if let Some(provider) = supplied.clone() {
                runtime.shared_insert(provider);
            }
            if withdrawn {
                runtime.shared_insert(rustok_channel::ports::in_process_active_selection_port(
                    db.clone(),
                ));
                runtime.shared_insert(rustok_channel::ports::in_process_shop_routes_read_port(
                    db.clone(),
                ));
                runtime.shared_insert::<Option<Active>>(None);
                runtime.shared_insert::<Option<Routes>>(None);
            }
            let result = build_shared_runtime_extensions_with_host_providers(
                &registry,
                &settings,
                runtime,
                crate::auth::test_auth_config(
                    "test-secret-key-for-unit-tests-only-32bytes!".into(),
                ),
            );
            if explicit && !(pricing && channel) {
                assert!(
                    result
                        .err()
                        .unwrap()
                        .to_string()
                        .contains("Pricing Channel provider requires both selected owners")
                );
                continue;
            }
            let extensions = result.unwrap();
            let host =
                extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
            let chosen = host.shared_get::<Option<PricingChannelRuntime>>().unwrap();
            assert_eq!(chosen.is_some(), pricing && channel);
            let active = host.shared_get::<Option<Active>>().unwrap();
            let routes = host.shared_get::<Option<Routes>>().unwrap();
            assert_eq!(active.is_some(), channel && !withdrawn);
            assert_eq!(routes.is_some(), channel && !withdrawn);
            if let Some(chosen) = chosen {
                assert!(chosen.reference_read().is_some() && chosen.write_reference().is_some());
                assert_eq!(chosen.active_selection().is_some(), !withdrawn);
                if let Some(supplied) = supplied {
                    assert!(Arc::ptr_eq(
                        &chosen.reference_read().unwrap(),
                        &supplied.reference_read().unwrap()
                    ));
                    assert!(Arc::ptr_eq(
                        &chosen.write_reference().unwrap(),
                        &supplied.write_reference().unwrap()
                    ));
                    if !withdrawn {
                        assert!(Arc::ptr_eq(
                            &chosen.active_selection().unwrap(),
                            &supplied.active_selection().unwrap()
                        ));
                    }
                }
            }
        }
    }

    #[cfg(feature = "mod-profiles")]
    #[tokio::test]
    async fn profile_taxonomy_provider_matches_selected_distribution() {
        use rustok_profiles::ProfileTaxonomyRuntime;
        let settings = RustokSettings::default();
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        for (owner_selected, explicit) in
            [(false, false), (true, false), (true, true), (false, true)]
        {
            let mut registry =
                ModuleRegistry::new().register(rustok_profiles::ProfilesModule::new());
            if owner_selected {
                registry = registry.register(rustok_taxonomy::TaxonomyModule);
            }
            let runtime = crate::services::server_runtime_context::ServerRuntimeContext::new(
                db.clone(),
                settings.clone(),
            );
            let selected = explicit
                .then(|| rustok_distribution::in_process_profiles_taxonomy_runtime(db.clone()));
            if let Some(provider) = selected.clone() {
                runtime.shared_insert(provider);
            }
            let result = build_shared_runtime_extensions_with_host_providers(
                &registry,
                &settings,
                runtime,
                crate::auth::test_auth_config(
                    "test-secret-key-for-unit-tests-only-32bytes!".into(),
                ),
            );
            if explicit && !owner_selected {
                assert!(
                    result
                        .err()
                        .unwrap()
                        .to_string()
                        .contains("Taxonomy tags provider requires the selected owner")
                );
                continue;
            }
            let extensions = result.unwrap();
            let host =
                extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
            let provider = host.shared_get::<ProfileTaxonomyRuntime>();
            assert_eq!(provider.is_some(), owner_selected);
            if let Some(selected) = selected {
                assert!(std::ptr::eq(
                    selected.read_port(),
                    provider.as_ref().unwrap().read_port()
                ));
                assert!(std::ptr::eq(
                    selected.write_port(),
                    provider.as_ref().unwrap().write_port()
                ));
            }
        }
    }

    #[cfg(feature = "mod-profiles")]
    #[tokio::test]
    async fn profile_taxonomy_provider_roundtrip_uses_real_distribution_adapter() {
        use rustok_core::{MigrationSource, events::TransactionalEventBus};
        use rustok_profiles::{
            ProfileMutationContext, ProfileMutationService, ProfileService, ProfileTaxonomyRuntime,
            ProfileVisibility, UpsertProfileInput,
        };
        use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
        use std::sync::Arc;
        let db = rustok_test_utils::db::setup_test_db().await;
        let schema = SchemaManager::new(&db);
        rustok_outbox::SysEventsMigration.up(&schema).await.unwrap();
        for migration in rustok_taxonomy::TaxonomyModule
            .migrations()
            .into_iter()
            .chain(rustok_profiles::ProfilesModule.migrations())
        {
            migration.up(&schema).await.unwrap();
        }
        let event_bus =
            TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone())));
        let registry = ModuleRegistry::new()
            .register(rustok_taxonomy::TaxonomyModule)
            .register(rustok_profiles::ProfilesModule::new());
        let settings = RustokSettings::default();
        let context = crate::services::server_runtime_context::ServerRuntimeContext::new(
            db.clone(),
            settings.clone(),
        );
        let extensions = build_shared_runtime_extensions_with_host_providers(
            &registry,
            &settings,
            context,
            crate::auth::test_auth_config("test-secret-key-for-unit-tests-only-32bytes!".into()),
        )
        .unwrap();
        let host =
            extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
        let provider = host.shared_get::<ProfileTaxonomyRuntime>();
        let tenant = uuid::Uuid::new_v4();
        let user = uuid::Uuid::new_v4();
        let profile = ProfileMutationService::new(&db, &event_bus)
            .with_taxonomy_runtime(provider.clone())
            .upsert_profile_with_event(
                ProfileMutationContext {
                    scope: rustok_api::StorageScope::try_from(tenant).unwrap(),
                    actor_id: user,
                    user_id: user,
                    default_locale: Some("en"),
                },
                UpsertProfileInput {
                    handle: "native-tags".into(),
                    display_name: "Native tags".into(),
                    bio: None,
                    tags: vec!["Rust".into(), "Rust!".into(), "Systems".into()],
                    avatar_media_id: None,
                    banner_media_id: None,
                    preferred_locale: Some("en".into()),
                    visibility: ProfileVisibility::Public,
                },
            )
            .await
            .unwrap();
        assert_eq!(profile.tags, vec!["Rust", "Systems"]);
        let read = ProfileService::new(db)
            .with_taxonomy_runtime(provider)
            .bind(rustok_api::StorageScope::try_from(tenant).unwrap())
            .get_profile(user, Some("fr"), Some("en"))
            .await
            .unwrap();
        assert_eq!(read.tags, profile.tags);
    }

    #[cfg(all(feature = "mod-forum", feature = "mod-profiles"))]
    #[tokio::test]
    async fn mention_reader_is_published_only_when_both_owners_are_selected() {
        use rustok_forum::{ForumModule, SharedForumMentionReader};
        use rustok_profiles::ProfilesModule;
        use std::sync::Arc;

        let settings = RustokSettings::default();
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");

        for (forum_selected, profiles_selected, explicit) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, true, false),
            (true, true, true),
            (false, true, true),
            (true, false, true),
        ] {
            let mut registry = ModuleRegistry::new();
            if forum_selected {
                registry = registry.register(ForumModule);
            }
            if profiles_selected {
                registry = registry.register(ProfilesModule::new());
            }
            let runtime_ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
                db.clone(),
                settings.clone(),
            );
            let supplied = explicit
                .then(|| rustok_distribution::in_process_forum_profiles_mention_reader(db.clone()));
            if let Some(reader) = supplied.clone() {
                runtime_ctx.shared_insert(reader);
            }
            let result = build_shared_runtime_extensions_with_host_providers(
                &registry,
                &settings,
                runtime_ctx,
                crate::auth::test_auth_config(
                    "test-secret-key-for-unit-tests-only-32bytes!".to_string(),
                ),
            );
            if explicit && !(forum_selected && profiles_selected) {
                assert!(
                    result
                        .err()
                        .unwrap()
                        .to_string()
                        .contains("requires the selected Forum and Profiles owners")
                );
                continue;
            }
            let extensions = result.expect("host runtime extensions should initialize");
            let from_extensions = extensions.get::<SharedForumMentionReader>();
            let host =
                extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
            let from_host = host.shared_get::<SharedForumMentionReader>();

            if forum_selected && profiles_selected {
                let reader = from_extensions.expect("both owners must publish the mention reader");
                assert!(Arc::ptr_eq(
                    reader,
                    &from_host.expect("host must preserve the provider")
                ));
                if let Some(supplied) = supplied {
                    assert!(Arc::ptr_eq(reader, &supplied));
                }
            } else {
                assert!(from_extensions.is_none());
                assert!(from_host.is_none());
            }
        }
    }

    #[cfg(all(feature = "mod-forum", feature = "mod-profiles"))]
    #[tokio::test]
    async fn forum_profiles_mention_adapter_rechecks_real_owner_in_caller_transaction() {
        use rustok_core::{MigrationSource, events::TransactionalEventBus};
        use rustok_forum::{ForumModule, SharedForumMentionReader};
        use rustok_profiles::{
            ProfileMutationContext, ProfileMutationService, ProfileVisibility, UpsertProfileInput,
        };
        use sea_orm::TransactionTrait;
        use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
        use std::sync::Arc;
        let db = rustok_test_utils::db::setup_test_db().await;
        let schema = SchemaManager::new(&db);
        rustok_outbox::SysEventsMigration.up(&schema).await.unwrap();
        for migration in rustok_taxonomy::TaxonomyModule
            .migrations()
            .into_iter()
            .chain(rustok_profiles::ProfilesModule.migrations())
        {
            migration.up(&schema).await.unwrap();
        }
        let events =
            TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone())));
        let tenant = uuid::Uuid::new_v4();
        let user = uuid::Uuid::new_v4();
        ProfileMutationService::new(&db, &events)
            .upsert_profile_with_event(
                ProfileMutationContext {
                    scope: rustok_api::StorageScope::try_from(tenant).unwrap(),
                    actor_id: user,
                    user_id: user,
                    default_locale: Some("en"),
                },
                UpsertProfileInput {
                    handle: "mention-target".into(),
                    display_name: "Mention target".into(),
                    bio: None,
                    tags: vec![],
                    avatar_media_id: None,
                    banner_media_id: None,
                    preferred_locale: Some("en".into()),
                    visibility: ProfileVisibility::Public,
                },
            )
            .await
            .unwrap();
        let registry = ModuleRegistry::new()
            .register(ForumModule)
            .register(rustok_profiles::ProfilesModule::new());
        let settings = RustokSettings::default();
        let context = crate::services::server_runtime_context::ServerRuntimeContext::new(
            db.clone(),
            settings.clone(),
        );
        let extensions = build_shared_runtime_extensions_with_host_providers(
            &registry,
            &settings,
            context,
            crate::auth::test_auth_config("test-secret-key-for-unit-tests-only-32bytes!".into()),
        )
        .unwrap();
        let host =
            extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
        let reader = host.shared_get::<SharedForumMentionReader>().unwrap();
        let handles = vec!["MENTION-TARGET".into(), "mention-target".into()];
        let before = reader
            .find_mention_targets(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                &handles,
                Some("fr"),
                Some("en"),
            )
            .await
            .unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before["mention-target"].user_id, user);
        assert!(
            reader
                .find_mention_targets(
                    rustok_api::StorageScope::try_from(uuid::Uuid::new_v4()).unwrap(),
                    &handles,
                    None,
                    None
                )
                .await
                .unwrap()
                .is_empty()
        );
        let txn = db.begin().await.unwrap();
        assert_eq!(
            reader
                .find_mention_targets_in_tx(&txn, tenant, &handles)
                .await
                .unwrap()["mention-target"]
                .user_id,
            user
        );
        txn.rollback().await.unwrap();
        ProfileMutationService::new(&db, &events)
            .update_profile_visibility_with_event(
                ProfileMutationContext {
                    scope: rustok_api::StorageScope::try_from(tenant).unwrap(),
                    actor_id: user,
                    user_id: user,
                    default_locale: Some("en"),
                },
                ProfileVisibility::Private,
            )
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        let rejected = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            reader.find_mention_targets_in_tx(&txn, tenant, &handles),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(rejected.is_empty());
        txn.rollback().await.unwrap();
        assert!(
            reader
                .find_mention_targets(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    &handles,
                    None,
                    None
                )
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(feature = "mod-notifications")]
    #[test]
    fn unselected_notifications_does_not_materialize_source_factories() {
        use super::install_selected_notification_sources;
        use rustok_core::{MigrationSource, ModuleRuntimeExtensions, RusToKModule};
        use rustok_notifications::api::{
            NotificationProviderError, NotificationProviderResult, NotificationSourceProvider,
            NotificationSourceProviderFactory, NotificationSourceSlug,
            notification_source_registry_from_extensions,
            register_notification_source_provider_factory,
        };
        use sea_orm_migration::MigrationTrait;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        struct UnavailableFactory(Arc<AtomicUsize>);
        impl NotificationSourceProviderFactory for UnavailableFactory {
            fn slug(&self) -> NotificationSourceSlug {
                NotificationSourceSlug::new("external-source").unwrap()
            }
            fn build(
                &self,
                _: &rustok_api::HostRuntimeContext,
            ) -> NotificationProviderResult<Arc<dyn NotificationSourceProvider>> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Err(NotificationProviderError::CapabilityUnavailable { retryable: true })
            }
        }

        struct ExternalSource(Arc<AtomicUsize>);
        impl MigrationSource for ExternalSource {
            fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
                Vec::new()
            }
        }
        impl RusToKModule for ExternalSource {
            fn slug(&self) -> &'static str {
                "external-source"
            }
            fn name(&self) -> &'static str {
                "External source"
            }
            fn description(&self) -> &'static str {
                "Source registration fixture"
            }
            fn version(&self) -> &'static str {
                "0.1.0"
            }
            fn register_runtime_extensions(
                &self,
                extensions: &mut ModuleRuntimeExtensions,
            ) -> rustok_core::Result<()> {
                register_notification_source_provider_factory(
                    extensions,
                    UnavailableFactory(self.0.clone()),
                )
                .map_err(|error| rustok_core::Error::Validation(error.to_string()))
            }
        }

        let db = sea_orm::DatabaseConnection::default();
        let calls = Arc::new(AtomicUsize::new(0));
        let bare = ModuleRegistry::new().register(ExternalSource(calls.clone()));
        let selected = bare
            .clone()
            .register(rustok_notifications::NotificationsModule);
        let mut extensions = bare.build_runtime_extensions().unwrap();
        install_selected_notification_sources(&db, &bare, &mut extensions).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(notification_source_registry_from_extensions(&extensions).is_none());
        assert!(install_selected_notification_sources(&db, &selected, &mut extensions).is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(notification_source_registry_from_extensions(&extensions).is_none());

        let mut extensions = ModuleRuntimeExtensions::default();
        install_selected_notification_sources(&db, &selected, &mut extensions).unwrap();
        assert!(notification_source_registry_from_extensions(&extensions).is_some());
    }

    #[cfg(feature = "mod-forum")]
    #[tokio::test]
    async fn forum_fact_adapters_are_published_only_for_selected_forum() {
        use super::install_selected_forum_facts;
        use crate::services::forum_posting_policy_facts::SharedForumPostingPolicyFactsComposer;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_core::ModuleRuntimeExtensions;
        use rustok_forum::{
            ForumModule, SharedForumAudienceFactsPort, SharedForumNotificationRecipientContextPort,
        };
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        for selected in [false, true] {
            let mut registry = ModuleRegistry::new();
            if selected {
                registry = registry.register(ForumModule);
            }
            let runtime = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
            let mut extensions = ModuleRuntimeExtensions::default();
            install_selected_forum_facts(&runtime, &registry, &mut extensions).unwrap();
            assert_eq!(
                extensions.contains::<SharedForumAudienceFactsPort>(),
                selected
            );
            assert_eq!(
                extensions.contains::<SharedForumPostingPolicyFactsComposer>(),
                selected
            );
            assert_eq!(
                extensions.contains::<SharedForumNotificationRecipientContextPort>(),
                selected
            );
            let host =
                extensions.apply_to_host_runtime(rustok_api::HostRuntimeContext::new(db.clone()));
            assert_eq!(
                host.shared_get::<SharedForumAudienceFactsPort>().is_some(),
                selected
            );

            if let Some(facts) = host.shared_get::<SharedForumAudienceFactsPort>() {
                // No Groups owner is selected and no Groups tables exist.
                // An exact group selector must report capability unavailable,
                // not query a compiled-but-unselected owner's storage.
                let tenant_id = uuid::Uuid::new_v4();
                let user_id = uuid::Uuid::new_v4();
                let context = rustok_api::PortContext::new(
                    tenant_id.to_string(),
                    rustok_api::PortActor::user(user_id.to_string()),
                    "en",
                    "selected-forum-facts",
                )
                .with_deadline(std::time::Duration::from_secs(2));
                let error = facts
                    .resolve_forum_audience_facts(
                        context,
                        rustok_forum::ForumAudienceFactsRequest {
                            tenant_id,
                            user_id,
                            include_trust_level: false,
                            channel_slugs: Vec::new(),
                            group_ids: vec![uuid::Uuid::new_v4()],
                        },
                    )
                    .await
                    .expect_err("unselected Groups cannot grant membership");
                assert_eq!(
                    error.code,
                    "forum.audience_facts.partial_provider_unavailable"
                );
                assert!(error.retryable);
            }
        }
    }

    #[cfg(all(
        feature = "mod-region",
        feature = "mod-inventory",
        feature = "mod-pricing",
        feature = "mod-fulfillment"
    ))]
    #[tokio::test]
    async fn native_translation_factories_follow_selected_owner_registry() {
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use std::collections::BTreeSet;
        let settings = RustokSettings::default();
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        for selected in [false, true] {
            let registry = ModuleRegistry::new();
            let registry = if selected {
                registry
                    .register(rustok_region::RegionModule)
                    .register(rustok_inventory::InventoryModule)
                    .register(rustok_pricing::PricingModule)
                    .register(rustok_fulfillment::FulfillmentModule)
            } else {
                registry
            };
            #[cfg(feature = "mod-reactions")]
            let registry = registry.register(rustok_reactions::ReactionsModule);
            #[cfg(feature = "mod-moderation")]
            let registry = registry.register(rustok_moderation::ModerationModule);
            let runtime_ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
            let extensions = build_shared_runtime_extensions_with_host_providers(
                &registry,
                &settings,
                runtime_ctx,
                crate::auth::test_auth_config("owner-translation-factory-selection".into()),
            )
            .expect("host composition should succeed");
            let descriptors = rustok_translation_targets::translation_target_registry(&extensions)
                .map(|registry| registry.descriptors())
                .unwrap_or_default();
            let relevant = descriptors
                .iter()
                .filter_map(|descriptor| {
                    let owner = descriptor.owner_slug.as_str();
                    matches!(owner, "region" | "inventory" | "pricing" | "fulfillment")
                        .then_some((owner, descriptor.resource_kind.as_str()))
                })
                .collect::<BTreeSet<_>>();
            if selected {
                assert_eq!(
                    relevant,
                    BTreeSet::from([
                        ("region", "region_copy"),
                        ("inventory", "stock_location_copy"),
                        ("pricing", "price_list_copy"),
                        ("fulfillment", "shipping_option_copy"),
                    ])
                );
            } else {
                assert!(relevant.is_empty());
            }
        }
    }

    #[tokio::test]
    async fn host_runtime_extensions_register_admin_mutation_providers() {
        let registry = ModuleRegistry::new();
        #[cfg(feature = "mod-reactions")]
        let registry = registry.register(rustok_reactions::ReactionsModule);
        #[cfg(feature = "mod-moderation")]
        let registry = registry.register(rustok_moderation::ModerationModule);
        let settings = RustokSettings::default();
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite should connect");
        let runtime_ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            db,
            settings.clone(),
        );
        #[cfg(feature = "mod-media")]
        let _media_storage_directory = {
            let directory = tempfile::tempdir().expect("temporary Media storage should initialize");
            let storage =
                rustok_storage::StorageRuntime::local(&rustok_storage::LocalStorageConfig {
                    base_dir: directory.path().display().to_string(),
                    base_url: "/media".to_string(),
                    fsync: false,
                })
                .expect("local Media storage runtime should initialize");
            runtime_ctx.shared_insert(storage);
            directory
        };

        let extensions = build_shared_runtime_extensions_with_host_providers(
            &registry,
            &settings,
            runtime_ctx.clone(),
            crate::auth::test_auth_config(
                "test-secret-key-for-unit-tests-only-32bytes!".to_string(),
            ),
        )
        .expect("host runtime extensions should initialize");

        #[cfg(feature = "mod-media")]
        {
            assert!(!extensions.contains::<rustok_media::MediaPublicImageProvider>());
            assert!(!runtime_ctx.shared_contains::<rustok_media::MediaPublicImageProvider>());
        }

        let native_rbac = extensions
            .apply_to_host_runtime(rustok_api::HostRuntimeContext::new(runtime_ctx.db_clone()))
            .shared_get::<rustok_rbac_ports::NativePermissionDecisionHandle>()
            .expect("native decision port should reach host runtime consumers");
        let key = "native:partner_reports:approve".parse().unwrap();
        assert!(native_rbac.0.allows(&key).await.is_err());

        assert!(extensions.contains::<rustok_auth::AuthLifecycleRuntime>());
        assert!(extensions.contains::<rustok_auth::AuthUserBackfillRuntime>());
        assert!(extensions.contains::<rustok_auth::OAuthAdminRuntime>());
        assert!(extensions.contains::<rustok_auth::UserAdminMutationRuntime>());
        #[cfg(feature = "mcp-host")]
        assert!(extensions.contains::<rustok_mcp::McpManagementRuntime>());
        #[cfg(feature = "mod-media")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "media"
                        && descriptor.resource_kind.as_str() == "asset"
                }))
        );
        #[cfg(feature = "mod-taxonomy")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "taxonomy"
                        && descriptor.resource_kind.as_str() == "term"
                }))
        );
        #[cfg(feature = "mod-blog")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "blog"
                        && descriptor.resource_kind.as_str() == "category"
                }))
        );
        #[cfg(feature = "mod-navigation")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "navigation"
                        && descriptor.resource_kind.as_str() == "menu"
                }))
        );
        #[cfg(feature = "mod-pages")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "pages"
                        && descriptor.resource_kind.as_str() == "page_metadata"
                }))
        );
        #[cfg(feature = "mod-product")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "product"
                        && descriptor.resource_kind.as_str() == "product"
                }))
        );
        #[cfg(feature = "mod-product")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "product"
                        && descriptor.resource_kind.as_str() == "variant"
                }))
        );
        #[cfg(feature = "mod-product")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "product"
                        && descriptor.resource_kind.as_str() == "image"
                }))
        );
        #[cfg(feature = "mod-product")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "product"
                        && descriptor.resource_kind.as_str() == "attribute"
                }))
        );
        #[cfg(feature = "mod-product")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "product"
                        && descriptor.resource_kind.as_str() == "attribute_schema"
                }))
        );
        #[cfg(feature = "mod-product")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "product"
                        && descriptor.resource_kind.as_str() == "category_form"
                }))
        );
        #[cfg(feature = "mod-product")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "product"
                        && descriptor.resource_kind.as_str() == "attribute_value"
                }))
        );
        #[cfg(feature = "mod-product")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "product"
                        && descriptor.resource_kind.as_str() == "variant_attribute_value"
                }))
        );
        #[cfg(feature = "mod-product")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "product"
                        && descriptor.resource_kind.as_str() == "category_seo"
                }))
        );
        #[cfg(feature = "mod-commerce")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "commerce"
                        && descriptor.resource_kind.as_str() == "collection_copy"
                }))
        );
        #[cfg(feature = "mod-inventory")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "inventory"
                        && descriptor.resource_kind.as_str() == "stock_location_copy"
                }))
        );
        #[cfg(feature = "mod-pricing")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "pricing"
                        && descriptor.resource_kind.as_str() == "price_list_copy"
                }))
        );
        #[cfg(feature = "mod-translation")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "modules"
                        && descriptor.resource_kind.as_str() == "static_settings"
                }))
        );
        #[cfg(feature = "mod-marketplace_seller")]
        assert!(
            !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                    descriptor.owner_slug.as_str() == "marketplace_seller"
                        && descriptor.resource_kind.as_str() == "seller_presentation"
                }))
        );
        #[cfg(feature = "mod-forum")]
        assert!(
            !extensions.contains::<rustok_forum::SharedForumNotificationRecipientContextPort>()
        );
        #[cfg(feature = "mod-forum")]
        assert!(!extensions.contains::<rustok_forum::SharedForumAudienceFactsPort>());
        #[cfg(feature = "mod-forum")]
        assert!(!extensions.contains::<
            crate::services::forum_posting_policy_facts::SharedForumPostingPolicyFactsComposer,
        >());
        #[cfg(feature = "mod-reactions")]
        assert!(
            rustok_reactions::api::reaction_subject_registry_from_extensions(extensions.as_ref())
                .is_some()
        );
        #[cfg(feature = "mod-moderation")]
        assert!(
            rustok_moderation::moderation_subject_adapter_registry_from_extensions(
                extensions.as_ref()
            )
            .is_some()
        );
        #[cfg(feature = "mod-notifications")]
        assert!(
            rustok_notifications::api::notification_source_registry_from_extensions(
                extensions.as_ref()
            )
            .is_none()
        );
        #[cfg(all(feature = "mod-notifications", feature = "mod-profiles"))]
        assert!(!extensions.contains::<rustok_notifications::NotificationRecipientPolicyRuntime>());
        #[cfg(feature = "mod-fulfillment")]
        {
            assert!(
                !rustok_translation_targets::translation_target_registry(extensions.as_ref())
                    .is_some_and(|registry| registry.descriptors().iter().any(|descriptor| {
                        descriptor.owner_slug.as_str() == "fulfillment"
                            && descriptor.resource_kind.as_str() == "shipping_option_copy"
                    }))
            );
            assert!(
                !extensions
                    .contains::<rustok_fulfillment::providers::FulfillmentProviderRegistry>()
            );
            assert!(
                !runtime_ctx
                    .shared_contains::<rustok_fulfillment::providers::FulfillmentProviderRegistry>(
                    )
            );
        }
        #[cfg(feature = "commerce-marketplace-financial")]
        assert!(extensions.contains::<rustok_commerce::MarketplaceFinancialRuntime>());
        #[cfg(all(feature = "commerce-marketplace-financial", feature = "mod-payment"))]
        assert!(extensions.contains::<rustok_payment_ports::PaymentProviderEventObservers>());
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use crate::common::settings::RuntimeHostMode;

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn child_worker_shutdown_take_waits_for_shared_registration_gate() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        ctx.shared_insert(42_u64);
        let registration = dispatcher_registration_lock(&ctx);
        let registration_guard = registration
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let snapshot_ctx = ctx.clone();
        let snapshot = tokio::task::spawn_blocking(move || {
            ready_tx.send(()).expect("notify snapshot worker ready");
            take_dispatcher_started_worker_for_shutdown::<u64>(&snapshot_ctx)
        });
        ready_rx.await.expect("shutdown take worker is scheduled");
        tokio::task::yield_now().await;
        assert!(
            !snapshot.is_finished(),
            "child workers cannot be removed while a startup publishes their handle"
        );
        drop(registration_guard);

        assert_eq!(snapshot.await.expect("shutdown take joins"), Some(42));
        assert!(!ctx.shared_contains::<u64>());
    }

    #[cfg(feature = "mod-payment")]
    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn payment_worker_waiting_for_gate_cannot_publish_after_stop() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let registration = dispatcher_registration_lock(&ctx);
        let registration_guard = registration
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let startup_ctx = ctx.clone();
        let startup = tokio::task::spawn_blocking(move || {
            ready_tx
                .send(())
                .expect("notify payment worker starter scheduled");
            spawn_payment_provider_event_worker_if_enabled(&startup_ctx)
        });
        ready_rx.await.expect("worker starter scheduled");
        tokio::task::yield_now().await;
        assert!(
            !startup.is_finished(),
            "payment worker publication must hold the gate"
        );

        crate::services::app_lifecycle::StopHandle::ensure(&ctx)
            .stop()
            .await;
        drop(registration_guard);
        assert!(
            startup.await.expect("worker starter joins").is_err(),
            "shutdown must not be reported as successful startup"
        );

        assert!(
            !ctx.shared_contains::<
                crate::services::payment_provider_event_worker::PaymentProviderEventWorkerHandle,
            >(),
            "shutdown must prevent payment worker publication after stop"
        );
        assert!(
            !ctx.shared_contains::<PaymentProviderEventWorkerReservation>(),
            "a rejected start releases the in-progress reservation"
        );
    }

    #[cfg(feature = "mod-payment")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_payment_recovery_starts_only_one_runtime_worker() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let arrivals = Arc::new(tokio::sync::Barrier::new(16));
        let mut calls = Vec::new();
        for _ in 0..16 {
            let ctx = ctx.clone();
            let arrivals = Arc::clone(&arrivals);
            calls.push(tokio::spawn(async move {
                arrivals.wait().await;
                spawn_payment_provider_event_worker_if_enabled(&ctx)
            }));
        }
        for call in calls {
            call.await
                .expect("worker composition should not panic")
                .expect("serialized concurrent startup succeeds");
        }
        let first_instance = ctx
            .shared_map::<
                crate::services::payment_provider_event_worker::PaymentProviderEventWorkerHandle,
                _,
            >(|worker| worker.instance_id())
            .expect("one payment recovery worker must be registered");
        assert!(ctx.shared_contains::<PaymentProviderEventWorkerReservation>());
        spawn_payment_provider_event_worker_if_enabled(&ctx)
            .expect("live worker permits idempotent startup");
        assert_eq!(
            ctx.shared_map::<
                crate::services::payment_provider_event_worker::PaymentProviderEventWorkerHandle,
                _,
            >(|worker| worker.instance_id()),
            Some(first_instance),
            "repeated startup cannot overwrite the owner handle"
        );

        crate::services::app_lifecycle::StopHandle::ensure(&ctx)
            .stop()
            .await;
        if let Some(worker) = ctx.shared_take::<
            crate::services::payment_provider_event_worker::PaymentProviderEventWorkerHandle,
        >() {
            tokio::time::timeout(std::time::Duration::from_secs(3), worker.join())
                .await
                .expect("payment recovery should stop cooperatively")
                .expect("payment recovery join should succeed");
        }
    }

    #[cfg(feature = "commerce-marketplace-financial")]
    #[test]
    fn marketplace_checkout_projection_selection_is_exact_and_withheld() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let registry = ModuleRegistry::new()
            .register(rustok_commerce::CommerceModule)
            .register(rustok_order::OrderModule);
        let order_runtime = rustok_order::OrderServiceRuntime::new(
            Some(flex::in_process_attached_values_transaction_port(
                flex_ports::FlexDonorRegistry::default(),
            )),
            Some(rustok_test_utils::locale_policy::fixture_channel_locale_policy()),
        );
        let events = rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(ctx.db_clone()),
        ));
        let port: MarketplaceCheckoutOrderProjection =
            rustok_order::in_process_checkout_order_projection_read_port(
                ctx.db_clone(),
                events.clone(),
                Some(order_runtime.clone()),
            );
        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(events.clone());
        assert!(
            select_marketplace_checkout_order_projection(
                &ctx,
                &registry,
                &extensions,
                order_runtime.clone()
            )
            .is_some()
        );
        let mut binding = rustok_order_ports::OrderCommerceBinding::default();
        binding
            .register_checkout_order_projection(port.clone())
            .unwrap();
        extensions.insert(binding);
        assert!(Arc::ptr_eq(
            &port,
            &select_marketplace_checkout_order_projection(
                &ctx,
                &registry,
                &extensions,
                order_runtime.clone()
            )
            .unwrap()
        ));
        extensions.insert(None::<MarketplaceCheckoutOrderProjection>);
        ctx.shared_insert(port.clone());
        assert!(
            select_marketplace_checkout_order_projection(
                &ctx,
                &registry,
                &extensions,
                order_runtime.clone()
            )
            .is_none()
        );
        let unrelated = ServerRuntimeContext::new(ctx.db_clone(), RustokSettings::default());
        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(events);
        extensions.insert(rustok_order_ports::OrderCommerceBinding::default());
        assert!(
            select_marketplace_checkout_order_projection(
                &unrelated,
                &registry,
                &extensions,
                order_runtime.clone()
            )
            .is_none()
        );
        assert!(
            select_marketplace_checkout_order_projection(
                &ctx,
                &ModuleRegistry::new(),
                &extensions,
                order_runtime
            )
            .is_none()
        );
    }

    #[cfg(feature = "commerce-marketplace-financial")]
    #[test]
    fn marketplace_payment_read_selection_shares_exact_binding_and_withdrawal() {
        use crate::services::commerce_provider_runtime::SelectedPaymentAdminRead;
        use rustok_payment_ports::PaymentCommerceBinding;
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let registry = ModuleRegistry::new()
            .register(rustok_commerce::CommerceModule)
            .register(rustok_payment::PaymentModule);
        let port: SelectedPaymentAdminRead =
            rustok_payment::in_process_payment_admin_read_port(ctx.db_clone());
        let mut extensions = ModuleRuntimeExtensions::default();
        assert!(select_marketplace_payment_admin_read(&ctx, &registry, &extensions).is_some());
        let mut binding = PaymentCommerceBinding::default();
        binding.register_admin_read(port.clone()).unwrap();
        extensions.insert(binding);
        assert!(Arc::ptr_eq(
            &port,
            &select_marketplace_payment_admin_read(&ctx, &registry, &extensions).unwrap()
        ));
        ctx.shared_insert(port.clone());
        extensions.insert(None::<SelectedPaymentAdminRead>);
        assert!(select_marketplace_payment_admin_read(&ctx, &registry, &extensions).is_none());
        assert!(
            select_marketplace_payment_admin_read(&ctx, &ModuleRegistry::new(), &extensions)
                .is_none()
        );
    }

    #[cfg(feature = "commerce-marketplace-financial")]
    #[test]
    fn marketplace_event_read_selection_shares_exact_binding_and_withdrawal() {
        use crate::services::commerce_provider_runtime::SelectedPaymentEventRead;
        use rustok_payment_ports::PaymentCommerceBinding;
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let registry = ModuleRegistry::new()
            .register(rustok_commerce::CommerceModule)
            .register(rustok_payment::PaymentModule);
        let selected = rustok_payment::in_process_payment_provider_event_read_port(ctx.db_clone());
        let mut extensions = ModuleRuntimeExtensions::default();
        let mut binding = PaymentCommerceBinding::default();
        binding
            .register_provider_event_read(selected.clone())
            .unwrap();
        extensions.insert(binding);
        assert!(Arc::ptr_eq(
            &selected,
            &select_marketplace_payment_event_read(&ctx, &registry, &extensions).unwrap()
        ));
        ctx.shared_insert(selected);
        extensions.insert(None::<SelectedPaymentEventRead>);
        assert!(select_marketplace_payment_event_read(&ctx, &registry, &extensions).is_none());
        assert!(
            select_marketplace_payment_event_read(&ctx, &ModuleRegistry::new(), &extensions)
                .is_none()
        );
    }

    #[cfg(feature = "mod-commerce")]
    #[test]
    fn paid_label_authority_selection_refuses_stale_and_unpaired_owner() {
        use rustok_fulfillment_ports::{
            FulfillmentAdminCreateCommandPort, PaidOrderLabelRecoveryBinding,
        };
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let registry = ModuleRegistry::new()
            .register(rustok_commerce::CommerceModule)
            .register(rustok_fulfillment::module::FulfillmentModule::new());
        let native_registry =
            rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider();
        let port = rustok_fulfillment::in_process_paid_order_label_recovery_port(
            ctx.db_clone(),
            native_registry.clone(),
        );
        let mut extensions = ModuleRuntimeExtensions::default();
        extensions.insert(native_registry.clone());
        assert!(select_paid_order_label_recovery(&ctx, &registry, &extensions).is_some());
        let mut binding = PaidOrderLabelRecoveryBinding::default();
        binding.register(port.clone()).unwrap();
        extensions.insert(binding);
        assert!(Arc::ptr_eq(
            &select_paid_order_label_recovery(&ctx, &registry, &extensions).unwrap(),
            &port
        ));
        extensions.insert(None::<PaidLabelRecovery>);
        assert!(select_paid_order_label_recovery(&ctx, &registry, &extensions).is_none());
        let mut unpaired = ModuleRuntimeExtensions::default();
        unpaired.insert(native_registry.clone());
        let writer: Arc<dyn FulfillmentAdminCreateCommandPort> =
            rustok_fulfillment::in_process_fulfillment_admin_create_command_port(
                ctx.db_clone(),
                native_registry,
            );
        unpaired.insert(Some(writer));
        assert!(select_paid_order_label_recovery(&ctx, &registry, &unpaired).is_none());
        assert!(
            select_paid_order_label_recovery(&ctx, &ModuleRegistry::new(), &extensions).is_none()
        );
    }

    #[cfg(feature = "mod-commerce")]
    #[tokio::test]
    async fn paid_order_label_readiness_follows_fulfillment_worker_election() {
        use crate::services::paid_order_label_worker::PaidOrderCreateLabelWorkerHandle;
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let snapshot = || {
            crate::services::app_lifecycle::runtime_worker_snapshots(&ctx)
                .into_iter()
                .find(|worker| worker.name == "paid_order_create_label")
                .expect("paid-order label worker inventory entry")
        };
        spawn_paid_order_label_worker_if_enabled(&ctx)
            .expect("absent optional fulfillment registry permits retry");
        assert!(!ctx.shared_contains::<PaidOrderLabelWorkerReservation>());
        assert!(!snapshot().required);
        assert_eq!(snapshot().finished, None);

        let port = rustok_fulfillment::in_process_paid_order_label_recovery_port(
            ctx.db_clone(),
            rustok_fulfillment::providers::FulfillmentProviderRegistry::with_manual_provider(),
        );
        ctx.shared_insert(Some(port.clone()));
        let mut withheld = ModuleRuntimeExtensions::default();
        withheld.insert(None::<PaidLabelRecovery>);
        ctx.shared_insert(Arc::new(withheld));
        spawn_paid_order_label_worker_if_enabled(&ctx)
            .expect("active withdrawal masks stale server binding");
        assert!(!ctx.shared_contains::<PaidOrderCreateLabelWorkerHandle>());
        let mut without_admission = ModuleRuntimeExtensions::default();
        without_admission.insert(Some(port.clone()));
        without_admission.insert(None::<PaidOrderAdmission>);
        let stale = rustok_order::in_process_paid_order_admission_read_port(ctx.db_clone());
        ctx.shared_insert(Some(stale));
        ctx.shared_insert(Arc::new(without_admission));
        spawn_paid_order_label_worker_if_enabled(&ctx)
            .expect("explicit Order admission withdrawal masks stale native admission");
        assert!(!ctx.shared_contains::<PaidOrderCreateLabelWorkerHandle>());
        assert!(!snapshot().required);
        let admission = rustok_order::in_process_paid_order_admission_read_port(ctx.db_clone());
        let mut selected = ModuleRuntimeExtensions::default();
        selected.insert(Some(port));
        selected.insert(Some(admission));
        ctx.shared_insert(Arc::new(selected));
        spawn_paid_order_label_worker_if_enabled(&ctx)
            .expect("selected paid-label authority enables the worker");
        assert!(ctx.shared_contains::<PaidOrderCreateLabelWorkerHandle>());
        assert!(snapshot().required);
        assert_eq!(snapshot().finished, Some(false));

        crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
            .await
            .expect("worker drains cleanly");
        assert!(snapshot().required);
        assert_eq!(snapshot().finished, None);
    }

    #[cfg(feature = "commerce-marketplace-financial")]
    #[tokio::test]
    async fn financial_recovery_readiness_follows_marketplace_worker_election() {
        use crate::services::marketplace_financial_worker::MarketplaceFinancialWorkerHandle;

        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let snapshot = || {
            crate::services::app_lifecycle::runtime_worker_snapshots(&ctx)
                .into_iter()
                .find(|worker| worker.name == "marketplace_financial_recovery")
                .expect("marketplace recovery worker inventory entry")
        };
        spawn_marketplace_financial_worker_if_enabled(&ctx)
            .expect("absent optional financial runtime permits retry");
        assert!(!ctx.shared_contains::<MarketplaceFinancialWorkerReservation>());
        assert!(!snapshot().required);
        assert_eq!(snapshot().finished, None);

        ctx.shared_insert(
            crate::services::commerce_provider_runtime::compose_marketplace_financial_runtime(
                ctx.db_clone(),
                rustok_marketplace_allocation::in_process_marketplace_allocation_runtime(
                    ctx.db_clone(),
                ),
                None,
                None,
                None,
            ),
        );
        spawn_marketplace_financial_worker_if_enabled(&ctx)
            .expect("financial runtime enables the worker");
        assert!(ctx.shared_contains::<MarketplaceFinancialWorkerHandle>());
        assert!(snapshot().required);
        assert_eq!(snapshot().finished, Some(false));

        crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
            .await
            .expect("worker drains cleanly");
        assert!(snapshot().required);
        assert_eq!(snapshot().finished, None);
    }

    #[cfg(feature = "mod-payment")]
    #[tokio::test]
    async fn stopped_host_does_not_register_payment_recovery_worker() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        crate::services::app_lifecycle::StopHandle::ensure(&ctx)
            .stop()
            .await;
        assert!(spawn_payment_provider_event_worker_if_enabled(&ctx).is_err());
        assert!(!ctx.shared_contains::<PaymentProviderEventWorkerReservation>());
        assert!(!ctx.shared_contains::<
            crate::services::payment_provider_event_worker::PaymentProviderEventWorkerHandle,
        >());
    }

    #[cfg(feature = "mod-payment")]
    #[tokio::test]
    async fn terminated_payment_recovery_handle_is_not_successful_startup() {
        use crate::services::payment_provider_event_worker::{
            PaymentProviderEventWorkerHandle, spawn_payment_provider_event_worker,
        };
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        // Stop only this task; the host is still accepting startup requests.
        let (_task_stop, stop_rx) = tokio::sync::watch::channel(true);
        let worker = spawn_payment_provider_event_worker(ctx.clone(), stop_rx);
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !worker.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("worker has exited");
        let instance_id = worker.instance_id();
        ctx.shared_insert(worker);

        let result = spawn_payment_provider_event_worker_if_enabled(&ctx);
        assert!(
            matches!(result, Err(Error::Message(message)) if message.contains("has terminated")),
            "a retained finished handle must fail repeated startup"
        );
        let retained =
            take_dispatcher_started_worker_for_shutdown::<PaymentProviderEventWorkerHandle>(&ctx)
                .expect("shutdown retains ownership of the terminated task");
        assert_eq!(retained.instance_id(), instance_id);
        retained.join().await.expect("terminated task joins");
    }

    #[test]
    fn concurrent_dispatcher_start_does_not_report_success_before_publication() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);

        let first = claim_module_dispatcher_start(&ctx)
            .expect("first starter may reserve")
            .expect("first starter owns the in-flight claim");
        assert!(ctx.shared_contains::<ModuleEventDispatcherReservation>());
        assert!(!ctx.shared_contains::<ModuleEventDispatcherHandle>());

        let contender = claim_module_dispatcher_start(&ctx);
        assert!(
            matches!(contender, Err(Error::Message(message)) if message.contains("in progress")),
            "the loser cannot report success before dispatcher publication"
        );
        drop(first);
        assert!(!ctx.shared_contains::<ModuleEventDispatcherReservation>());
        let retry = claim_module_dispatcher_start(&ctx)
            .expect("failed or cancelled bootstrap permits a retry")
            .expect("the retry takes the released claim");
        drop(retry);
    }

    #[test]
    fn dispatcher_start_claim_is_released_on_unwind() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let cancelled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _reservation = claim_module_dispatcher_start(&ctx)
                .expect("claim should work")
                .expect("first owner");
            panic!("simulate panic during synchronous extension construction");
        }));
        assert!(cancelled.is_err());
        assert!(!ctx.shared_contains::<ModuleEventDispatcherReservation>());
        let recovered = claim_module_dispatcher_start(&ctx)
            .expect("retry after unwind")
            .expect("claim was released by guard drop");
        drop(recovered);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn dispatcher_registration_rechecks_stop_after_waiting_for_shutdown_gate() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let registration = super::dispatcher_registration_lock(&ctx);
        let registration_guard = registration
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let startup_ctx = ctx.clone();
        let startup = tokio::task::spawn_blocking(move || {
            entered_tx
                .send(())
                .expect("notify dispatcher startup entered");
            super::start_module_event_dispatcher(
                &startup_ctx,
                EventDispatcher::new(EventBus::new()),
                0,
            )
        });
        entered_rx
            .await
            .expect("startup attempt entered blocking thread");
        tokio::task::yield_now().await;
        assert!(
            !startup.is_finished(),
            "registration cannot publish while shutdown holds its snapshot gate"
        );

        crate::services::app_lifecycle::StopHandle::ensure(&ctx)
            .stop()
            .await;
        drop(registration_guard);

        assert!(
            matches!(startup.await.expect("startup thread joins"), Err(Error::Message(message)) if message.contains("shutdown")),
            "late direct dispatcher start must fail after stop was requested"
        );
        assert!(!ctx.shared_contains::<ModuleEventDispatcherHandle>());
        assert!(!ctx.shared_contains::<ModuleEventDispatcherRequirement>());
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn dispatcher_shutdown_snapshot_waits_for_registration_gate() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let registration = super::dispatcher_registration_lock(&ctx);
        let registration_guard = registration
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        let handle = ModuleEventDispatcherHandle::for_test();
        ctx.shared_insert(handle);
        ctx.shared_insert(ModuleEventDispatcherRequirement(true));

        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let snapshot_ctx = ctx.clone();
        let snapshot = tokio::task::spawn_blocking(move || {
            entered_tx
                .send(())
                .expect("notify shutdown snapshot thread entered");
            super::take_module_dispatcher_for_shutdown(&snapshot_ctx)
        });
        entered_rx.await.expect("shutdown snapshot thread entered");
        tokio::task::yield_now().await;
        assert!(
            !snapshot.is_finished(),
            "shutdown must not take a dispatcher handle midway through registration"
        );
        drop(registration_guard);

        let handle = snapshot
            .await
            .expect("shutdown snapshot task joins")
            .expect("published dispatcher remains owned by shutdown");
        assert!(!ctx.shared_contains::<ModuleEventDispatcherHandle>());
        handle.request_stop();
        handle
            .join()
            .await
            .expect("dispatcher drains after snapshot");
    }

    #[tokio::test]
    async fn dispatcher_start_requires_live_handle_and_published_listener_flag() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let ctx = ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), settings);
        let reservation = claim_module_dispatcher_start(&ctx)
            .expect("first admission")
            .expect("first owner");
        ctx.shared_insert(ModuleEventDispatcherHandle::for_test());

        assert!(
            matches!(claim_module_dispatcher_start(&ctx), Err(Error::Message(message)) if message.contains("not ready")),
            "publishing a handle before the required listener flag is not success"
        );
        ctx.shared_insert(ModuleEventDispatcherRequirement(true));
        assert!(
            matches!(claim_module_dispatcher_start(&ctx), Ok(None)),
            "a live dispatcher and listener flag are idempotently ready"
        );
        reservation.commit();

        let handle = ctx
            .shared_take::<ModuleEventDispatcherHandle>()
            .expect("mock dispatcher is present");
        handle.request_stop();
        handle.join().await.expect("mock dispatcher shuts down");
        assert!(
            ctx.shared_get::<ModuleEventDispatcherRequirement>()
                .is_some_and(|value| value.0),
            "the flag remains registered even after worker shutdown"
        );
        assert!(
            matches!(claim_module_dispatcher_start(&ctx), Err(Error::Message(message)) if message.contains("in progress")),
            "a committed claim without a worker cannot be treated as readiness"
        );
    }

    #[test]
    fn module_event_dispatcher_runs_only_in_background_worker_profiles() {
        for mode in [RuntimeHostMode::Full, RuntimeHostMode::Worker] {
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = mode;
            assert!(module_event_dispatcher_enabled(&settings));
        }
        for mode in [
            RuntimeHostMode::Api,
            RuntimeHostMode::AdminSsr,
            RuntimeHostMode::StorefrontSsr,
            RuntimeHostMode::RegistryOnly,
        ] {
            let mut settings = RustokSettings::default();
            settings.runtime.host_mode = mode;
            assert!(!module_event_dispatcher_enabled(&settings));
        }
    }

    #[cfg(feature = "mod-product")]
    #[tokio::test]
    async fn live_dispatcher_retry_still_starts_missing_product_media_worker() {
        use super::{ModuleEventDispatcherHandle, ModuleEventDispatcherRequirement};
        use crate::common::settings::{EventDeliveryProfile, RuntimeHostMode};
        use crate::services::event_transport_factory::EventRuntime;
        use crate::services::product_media_release_worker::ProductMediaReleaseWorkerHandle;
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use crate::services::stop_handle::StopHandle;
        use rustok_core::events::{EventTransport, MemoryTransport};
        use std::sync::Arc;

        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("test database");
        let ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
        let registry = ModuleRegistry::new();
        let extensions = build_shared_runtime_extensions(&registry, &settings)
            .expect("empty registry has valid extensions");
        let transport: Arc<dyn EventTransport> = Arc::new(rustok_outbox::OutboxTransport::new(db));
        ctx.shared_insert(Arc::new(EventRuntime {
            delivery_profile: EventDeliveryProfile::Outbox,
            iggy_mode: None,
            iggy_consumer_runtime: None,
            transport,
            listener_bus: MemoryTransport::with_capacity(8).event_bus(),
            relay_config: None,
            outbox_retention: None,
            owner_receipt_retention: None,
            channel_capacity: 8,
            relay_fallback_active: false,
        }));
        ctx.shared_insert(ModuleEventDispatcherHandle::for_test());
        ctx.shared_insert(ModuleEventDispatcherRequirement(true));
        assert!(!ctx.shared_contains::<ProductMediaReleaseWorkerHandle>());

        // The first dispatcher pass already published the required listener,
        // but the independent Product Media worker handle was not published.
        super::spawn_module_event_dispatcher(&ctx, &registry, extensions.clone())
            .expect("repeat dispatcher bootstrap must retry optional recovery");
        assert!(ctx.shared_contains::<ProductMediaReleaseWorkerHandle>());
        super::spawn_module_event_dispatcher(&ctx, &registry, extensions)
            .expect("repeat recovery startup stays idempotent");

        StopHandle::ensure(&ctx).stop().await;
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            ctx.shared_take::<ProductMediaReleaseWorkerHandle>()
                .expect("worker must remain registered for shutdown")
                .join(),
        )
        .await
        .expect("Product Media worker exits after stop")
        .expect("Product Media task joins");
        let dispatcher = ctx
            .shared_take::<ModuleEventDispatcherHandle>()
            .expect("dispatcher remains registered");
        dispatcher.request_stop();
        tokio::time::timeout(std::time::Duration::from_secs(2), dispatcher.join())
            .await
            .expect("dispatcher exits")
            .expect("dispatcher task joins");
    }

    #[test]
    fn missing_event_runtime_fails_before_any_module_worker_is_spawned() {
        let mut settings = RustokSettings::default();
        settings.runtime.host_mode = RuntimeHostMode::Worker;
        let registry = ModuleRegistry::new();
        let extensions = build_shared_runtime_extensions(&registry, &settings)
            .expect("empty module registry can build extensions");
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            settings,
        );

        let error = spawn_module_event_dispatcher(&ctx, &registry, extensions)
            .expect_err("worker host requires EventRuntime before starting any child");
        assert!(matches!(
            error,
            crate::error::Error::Message(ref message)
                if message.contains("EventRuntime must be initialized")
        ));
        assert!(!ctx.shared_contains::<ModuleEventDispatcherHandle>());
        #[cfg(feature = "mod-payment")]
        assert!(!ctx.shared_contains::<
            crate::services::payment_provider_event_worker::PaymentProviderEventWorkerHandle,
        >());
        #[cfg(feature = "mod-product")]
        assert!(!ctx.shared_contains::<
            crate::services::product_media_release_worker::ProductMediaReleaseWorkerHandle,
        >());
        #[cfg(feature = "mod-commerce")]
        assert!(!ctx.shared_contains::<
            crate::services::paid_order_label_worker::PaidOrderCreateLabelWorkerHandle,
        >());
        #[cfg(feature = "commerce-marketplace-financial")]
        assert!(!ctx.shared_contains::<
            crate::services::marketplace_financial_worker::MarketplaceFinancialWorkerHandle,
        >());
    }

    #[tokio::test]
    async fn empty_listener_set_binds_an_explicit_registry_for_transport_routing() {
        use rustok_core::events::{EventTransport, MemoryTransport};
        use rustok_events::{
            ContractEventEnvelope, DomainEvent, EventEnvelope, ProductIndexRefreshEvent,
        };
        use uuid::Uuid;

        let memory = MemoryTransport::with_capacity(8);
        let bus = memory.event_bus();
        let ctx = crate::services::server_runtime_context::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );

        start_module_event_dispatcher(&ctx, EventDispatcher::new(bus.clone()), 0)
            .expect("empty listener registry should start");

        assert_eq!(
            ctx.shared_get::<ModuleEventDispatcherRequirement>()
                .map(|requirement| requirement.0),
            Some(true),
            "the explicit empty registry is still required by the worker transport"
        );
        assert_eq!(
            ctx.shared_map::<ModuleEventDispatcherHandle, _>(|handle| !handle.is_finished()),
            Some(true)
        );

        let remote_only = ContractEventEnvelope::new(
            Uuid::new_v4(),
            None,
            ProductIndexRefreshEvent::VariantRefreshRequested {
                product_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
                source_version: 1,
            },
        )
        .expect("remote-only contract envelope");
        assert!(
            !bus.has_contract_handler(&remote_only)
                .expect("an empty registry is initialized, not unavailable")
        );

        let tenant_id = Uuid::new_v4();
        let root_event =
            EventEnvelope::new(tenant_id, None, DomainEvent::TenantUpdated { tenant_id });
        memory
            .publish(root_event)
            .await
            .expect("the empty dispatcher must keep the root-event receiver bound");

        let handle = ctx
            .shared_take::<ModuleEventDispatcherHandle>()
            .expect("dispatcher handle should be owned by the runtime context");
        handle.request_stop();
        handle.join().await.expect("empty dispatcher should drain");
    }

    #[tokio::test]
    async fn dispatcher_handle_aborts_and_joins_the_receive_loop() {
        let bus = EventBus::new();
        let running = EventDispatcher::new(bus).start();
        let handle = ModuleEventDispatcherHandle { running };
        assert!(!handle.is_finished());
        handle.abort();
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), handle.join()).await;
        assert!(matches!(result, Ok(Err(error)) if error.is_cancelled()));
    }

    #[tokio::test]
    async fn dispatcher_handle_requests_cooperative_stop_and_joins() {
        let bus = EventBus::new();
        let running = EventDispatcher::new(bus).start();
        let handle = ModuleEventDispatcherHandle { running };
        handle.request_stop();
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), handle.join()).await;
        assert!(matches!(result, Ok(Ok(()))));
    }
}
