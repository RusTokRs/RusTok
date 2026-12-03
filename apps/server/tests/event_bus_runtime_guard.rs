use std::sync::Arc;
use std::time::Duration;

use rustok_core::events::{EventBus, EventDispatcher, HandlerBuilder, MemoryTransport};
use rustok_events::{DomainEvent, EventEnvelope};
use rustok_outbox::entity::SysEventStatus;
use rustok_outbox::{OutboxRelay, OutboxTransport, SysEvents, SysEventsMigration};
use rustok_server::common::settings::{EventDeliveryProfile, RustokSettings};
use rustok_server::services::app_lifecycle::{
    OutboxRelayWorkerHandle, connect_runtime_workers_with_runtime, shutdown_runtime_workers,
};
use rustok_server::services::event_transport_factory::{
    EventRuntime, RelayRuntimeConfig, build_event_runtime,
};
use rustok_server::services::server_runtime_context::ServerRuntimeContext;
use rustok_test_utils::db::setup_test_db;
use sea_orm::{EntityTrait, TransactionTrait};
use sea_orm_migration::{MigrationTrait, MigratorTrait, SchemaManager};
use uuid::Uuid;

#[tokio::test]
async fn local_outbox_delivers_a_committed_event_to_its_module_handler() {
    let db = match std::env::var("RUSTOK_OUTBOX_PROFILE_TEST_DATABASE_URL") {
        Ok(url) => sea_orm::Database::connect(url).await.unwrap(),
        Err(std::env::VarError::NotPresent) => setup_test_db().await,
        Err(error) => panic!("invalid Outbox profile test database URL: {error}"),
    };
    let schema = SchemaManager::new(&db);
    SysEventsMigration.up(&schema).await.unwrap();
    // The server relay projects artifact subscriptions before local delivery.
    let artifact_schema = [
        "m20260711_000001_module_artifact_installations",
        "m20260713_000002_module_artifact_admissions",
        "m20260715_000006_module_artifact_uninstall_operations",
        "m20260716_000009_artifact_tenant_lifecycle",
    ];
    let mut installed = 0;
    for migration in rustok_modules::migrations::migrations() {
        if artifact_schema.contains(&migration.name()) {
            migration.up(&schema).await.unwrap();
            installed += 1;
        }
    }
    assert_eq!(installed, artifact_schema.len());
    let profile_migration = rustok_migrations::SqliteTestMigrator::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20260723_000001_create_event_delivery_settings")
        .expect("event delivery settings migration");
    profile_migration.up(&schema).await.unwrap();

    let mut settings = RustokSettings::default();
    settings.events.delivery_profile = EventDeliveryProfile::Outbox;
    let ctx = ServerRuntimeContext::new(db.clone(), settings);
    ctx.shared_insert(rustok_cache::CacheService::from_url(None));
    let runtime = build_event_runtime(&ctx).await.unwrap();
    assert_eq!(runtime.delivery_profile, EventDeliveryProfile::Outbox);
    assert!(!ctx.shared_contains::<Arc<rustok_iggy::IggyTransport>>());

    let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
    let mut dispatcher = EventDispatcher::new(runtime.listener_bus.clone());
    dispatcher.register(HandlerBuilder::new(
        "count local logins",
        |event: &DomainEvent| matches!(event, DomainEvent::UserLoggedIn { .. }),
        move |envelope: EventEnvelope| {
            let sent = sent.clone();
            async move {
                sent.send(envelope.id)
                    .map_err(|error| rustok_core::Error::External(error.to_string()))
            }
        },
    ));
    let dispatcher = dispatcher.start_with_contract_delivery().unwrap();

    let event = EventEnvelope::new(
        Uuid::new_v4(),
        None,
        DomainEvent::UserLoggedIn {
            user_id: Uuid::new_v4(),
        },
    );
    let transaction = db.begin().await.unwrap();
    runtime
        .transport
        .write_root_in_transaction(&transaction, event.clone())
        .await
        .unwrap();
    transaction.rollback().await.unwrap();
    assert!(
        SysEvents::find_by_id(event.id)
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );

    let transaction = db.begin().await.unwrap();
    runtime
        .transport
        .write_root_in_transaction(&transaction, event.clone())
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    let current = SysEvents::find_by_id(event.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.status, SysEventStatus::Pending);
    assert!(matches!(
        received.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));

    let relay = &runtime.relay_config.as_ref().unwrap().relay;
    assert_eq!(relay.process_pending_once(Some(1)).await.unwrap(), 1);
    let current = SysEvents::find_by_id(event.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        current.status,
        SysEventStatus::Dispatched,
        "{:?}",
        current.last_error
    );
    assert_eq!(received.try_recv().unwrap(), event.id);
    assert_eq!(relay.process_pending_once(Some(1)).await.unwrap(), 0);
    assert!(matches!(
        received.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));

    dispatcher.stop().await.unwrap();
    shutdown_runtime_workers(&ctx).await.unwrap();
}

#[test]
fn event_bus_runtime_is_atomically_owned_and_restartable() {
    let source = include_str!("../src/services/event_bus.rs");

    let lock_registration = source
        .find("shared_insert_if_absent(EventBusStartLock::default())")
        .expect("event bus startup must register one context-owned start lock");
    let lock_acquisition = source
        .find("let _start_guard = start_lock")
        .expect("event bus startup must acquire the start lock");
    let bus_lookup = source
        .find("shared_get::<SharedEventBus>()")
        .expect("event bus startup must reuse the shared bus");
    assert!(lock_registration < lock_acquisition);
    assert!(lock_acquisition < bus_lookup);

    assert!(source.contains("struct AbortOnDropEventForwarderTask"));
    assert!(source.contains("impl Drop for AbortOnDropEventForwarderTask"));
    assert!(source.contains("self.task.abort();"));
    assert!(source.contains("pub fn is_running(&self) -> bool"));
    assert!(source.contains("Event forwarder stopped; replacing supervised runtime"));

    assert!(source.contains("async fn supervise_event_forwarder"));
    assert!(source.contains(".catch_unwind()"));
    assert!(source.contains("Event forwarder panicked; restarting"));
    assert!(source.contains("Event forwarder exited unexpectedly; restarting"));
    assert!(source.contains("EVENT_FORWARDER_RESTART_DELAY"));
    assert!(source.contains("Failed to publish domain event to transport"));
    assert!(source.contains("\"server_event_forwarder\""));
    assert!(source.contains("\"publish\""));

    assert!(!source.contains("EventForwarderHandle {\n        _handle:"));
}

#[test]
fn configured_event_runtime_is_published_before_dispatcher_startup() {
    let factory = include_str!("../src/services/event_transport_factory.rs");
    let bootstrap = include_str!("../src/services/app_runtime.rs");

    let shared_runtime = factory
        .find("ctx.shared_insert(Arc::new(runtime.clone()))")
        .expect("event runtime factory must publish the configured runtime before returning");
    let factory_return = factory
        .find("Ok(runtime)")
        .expect("event runtime factory must return the published runtime");
    assert!(shared_runtime < factory_return);

    let build = bootstrap
        .find("let event_runtime = build_event_runtime(&runtime_ctx).await?")
        .expect("bootstrap must build the event runtime before listener startup");
    let dispatcher = bootstrap
        .find("spawn_module_event_dispatcher(&runtime_ctx")
        .expect("bootstrap must start the module dispatcher");
    assert!(build < dispatcher);
}

#[test]
fn terminal_event_forwarder_is_critical_in_runtime_guardrails() {
    let source = include_str!("../src/services/runtime_guardrails.rs");
    let forwarder = source
        .find("ctx.shared_get::<EventForwarderHandle>()")
        .expect("runtime guardrails must observe the event forwarder handle");
    let rbac = source
        .find("ctx.shared_get::<RbacCacheInvalidationListenerHandle>()")
        .expect("existing critical worker guard must remain present");

    assert!(forwarder < rbac);
    assert!(source.contains("event bus transport forwarder"));
    assert!(source.contains("ctx.shared_get::<EventForwarderHandle>()"));
    assert!(source.contains(".map(|handle| handle.is_running())"));
    assert!(source.contains("RuntimeGuardrailStatus::Critical"));
}

#[tokio::test]
async fn broker_only_relay_waits_for_its_module_delivery_runtime() {
    let db = setup_test_db().await;
    let mut settings = RustokSettings::default();
    settings.runtime.background_workers.seo_bulk_enabled = false;
    settings.runtime.background_workers.seo_sitemap_enabled = false;
    settings.runtime.background_workers.seo_index_repair_enabled = false;
    let ctx = ServerRuntimeContext::new(db.clone(), settings);
    ctx.shared_insert(rustok_storage::StorageRuntime::in_memory());
    ctx.shared_insert(Arc::new(EventRuntime {
        delivery_profile: EventDeliveryProfile::OutboxIggy,
        iggy_mode: Some(rustok_iggy::IggyMode::External),
        transport: Arc::new(OutboxTransport::new(db.clone())),
        listener_bus: EventBus::new(),
        relay_config: Some(RelayRuntimeConfig {
            interval: Duration::from_secs(1),
            relay: OutboxRelay::new(db, Arc::new(MemoryTransport::new())),
        }),
        outbox_retention: None,
        channel_capacity: 128,
        relay_fallback_active: false,
    }));

    let error = connect_runtime_workers_with_runtime(ctx.clone())
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Iggy module delivery is missing")
    );
    assert!(!ctx.shared_contains::<OutboxRelayWorkerHandle>());
}
