#![cfg(feature = "mod-pages")]

use std::error::Error as StdError;
use std::sync::Arc;

use rustok_cache::CacheService;
use rustok_core::events::{EventDispatcher, HandlerBuilder, ReliabilityLevel};
use rustok_events::{DomainEvent, EventEnvelope};
use rustok_migrations::SqliteTestMigrator as Migrator;
use rustok_outbox::SysEvents;
use rustok_outbox::entity::SysEventStatus;
use rustok_pages::{PAGES_CACHE_ENTITY_KIND, PageCacheGenerationSnapshot, PagesCacheReadPort};
use rustok_server::common::settings::{EventDeliveryProfile, RustokSettings};
use rustok_server::services::event_transport_factory::{EventRuntime, build_event_runtime};
use rustok_server::services::pages_cache_invalidation::ServerPagesCachePort;
use rustok_server::services::server_runtime_context::ServerRuntimeContext;
use rustok_test_utils::db::setup_test_db_with_migrations;
use sea_orm::EntityTrait;
use tokio::sync::mpsc::{self, error::TryRecvError};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn StdError + Send + Sync>>;

struct ProfileFixture {
    ctx: ServerRuntimeContext,
    cache: CacheService,
    runtime: EventRuntime,
}

impl ProfileFixture {
    async fn build(profile: EventDeliveryProfile) -> TestResult<Self> {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let mut settings = RustokSettings::default();
        settings.events.delivery_profile = profile;
        settings.events.channel_capacity = 8;
        settings.events.relay_batch_size = 1;
        settings.events.relay_max_concurrency = 1;
        settings.events.relay_interval_ms = 1;
        settings.events.relay_retry_policy.base_backoff_ms = 1;
        settings.events.relay_retry_policy.max_backoff_ms = 1;

        let ctx = ServerRuntimeContext::new(db, settings);
        if profile.requires_iggy() {
            ctx.shared_insert(rustok_core::ModuleRegistry::new());
            ctx.shared_insert(rustok_events_module::EventModuleSelection::from_slugs([
                "iggy_connector",
            ]));
            rustok_server::services::iggy_connector_settings_service::select_connector_settings(
                &ctx,
            );
        }
        let cache = CacheService::from_url(None);
        ctx.shared_insert(cache.clone());
        let runtime = build_event_runtime(&ctx).await?;
        Ok(Self {
            ctx,
            cache,
            runtime,
        })
    }

    fn page_published(&self) -> EventEnvelope {
        EventEnvelope::new(
            Uuid::new_v4(),
            None,
            DomainEvent::NodePublished {
                node_id: Uuid::new_v4(),
                kind: PAGES_CACHE_ENTITY_KIND.to_string(),
            },
        )
    }

    fn pages_port(&self) -> Arc<ServerPagesCachePort> {
        Arc::new(ServerPagesCachePort::new(&self.cache))
    }

    async fn generations(&self, tenant_id: Uuid) -> TestResult<PageCacheGenerationSnapshot> {
        Ok(self.pages_port().generation_snapshot(tenant_id).await?)
    }
}

#[tokio::test]
async fn outbox_profile_delivers_to_module_listeners_without_rotating_pages_cache() -> TestResult<()>
{
    let fixture = ProfileFixture::build(EventDeliveryProfile::Outbox).await?;
    assert_eq!(
        fixture.runtime.delivery_profile,
        EventDeliveryProfile::Outbox
    );
    assert_eq!(
        fixture.runtime.transport.reliability_level(),
        ReliabilityLevel::Outbox
    );
    let relay = fixture
        .runtime
        .relay_config
        .as_ref()
        .ok_or_else(|| std::io::Error::other("Outbox runtime is missing its relay"))?
        .relay
        .clone();

    let (sent, mut listener) = mpsc::unbounded_channel();
    let mut dispatcher = EventDispatcher::new(fixture.runtime.listener_bus.clone());
    dispatcher.register(HandlerBuilder::new(
        "observe page publication",
        |event: &DomainEvent| matches!(event, DomainEvent::NodePublished { .. }),
        move |envelope: EventEnvelope| {
            let sent = sent.clone();
            async move {
                sent.send(envelope)
                    .map_err(|error| rustok_core::Error::External(error.to_string()))
            }
        },
    ));
    let dispatcher = dispatcher.start_with_contract_delivery()?;
    let envelope = fixture.page_published();
    fixture.runtime.transport.publish(envelope.clone()).await?;

    let pending = SysEvents::find_by_id(envelope.id)
        .one(fixture.ctx.db())
        .await?
        .ok_or_else(|| std::io::Error::other("Outbox publish did not persist an event"))?;
    assert_eq!(pending.status, SysEventStatus::Pending);
    assert_eq!(pending.retry_count, 0);
    assert!(pending.dispatched_at.is_none());
    assert_eq!(
        fixture.generations(envelope.tenant_id).await?,
        PageCacheGenerationSnapshot::default()
    );
    assert!(matches!(listener.try_recv(), Err(TryRecvError::Empty)));

    assert_eq!(relay.process_pending_once(Some(1)).await?, 1);

    let delivered = listener.try_recv()?;
    assert_eq!(delivered.id, envelope.id);
    assert_eq!(delivered.correlation_id, envelope.correlation_id);
    assert_eq!(
        fixture.generations(envelope.tenant_id).await?,
        PageCacheGenerationSnapshot::default()
    );

    let dispatched = SysEvents::find_by_id(envelope.id)
        .one(fixture.ctx.db())
        .await?
        .ok_or_else(|| std::io::Error::other("relayed Outbox event disappeared"))?;
    assert_eq!(dispatched.status, SysEventStatus::Dispatched);
    assert_eq!(dispatched.retry_count, 0);
    assert!(dispatched.dispatched_at.is_some());
    assert!(dispatched.last_error.is_none());
    assert!(dispatched.next_attempt_at.is_none());
    assert!(dispatched.claimed_by.is_none());
    assert!(dispatched.claimed_at.is_none());

    dispatcher.stop().await?;
    Ok(())
}
