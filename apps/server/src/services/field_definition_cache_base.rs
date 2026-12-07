//! Cache for Flex field definitions schema/list queries.

use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt;
use moka::future::Cache;
use rustok_core::{EventBus, EventConsumerRuntime};
use tokio::task::JoinHandle;
use uuid::Uuid;

use flex::FieldDefinitionView;

use crate::services::server_runtime_context::ServerRuntimeContext;

const FIELD_DEFINITION_CACHE_TTL: Duration = Duration::from_secs(30);
const FIELD_DEFINITION_CACHE_MAX_WEIGHT_BYTES: u64 = 16 * 1024 * 1024;
const FIELD_DEFINITION_CACHE_MAX_GENERATION_KEYS: usize = 4_096;
const FIELD_DEFINITION_INVALIDATION_RESTART_DELAY: Duration = Duration::from_secs(1);
const FIELD_DEFINITION_INVALIDATION_CHANNEL: &str = "field_definition_cache_invalidator";

#[derive(Clone)]
struct FieldDefinitionCacheEntry {
    generation: u64,
    rows: Vec<FieldDefinitionView>,
}

#[derive(Default)]
struct FieldDefinitionCacheGenerationState {
    cache_epoch: u32,
    keys: HashMap<(Uuid, String), u32>,
}

#[derive(Clone)]
pub struct FieldDefinitionCache {
    inner: Cache<(Uuid, String), FieldDefinitionCacheEntry>,
    generations: Arc<Mutex<FieldDefinitionCacheGenerationState>>,
}

#[derive(Clone)]
pub struct SharedFieldDefinitionCache(pub Arc<FieldDefinitionCache>);

struct FieldDefinitionCacheInvalidationRuntime {
    cache: Arc<FieldDefinitionCache>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl Drop for FieldDefinitionCacheInvalidationRuntime {
    fn drop(&mut self) {
        if let Some(task) = self
            .task
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            task.abort();
        }
    }
}

#[derive(Clone)]
pub struct FieldDefinitionCacheInvalidationHandle(Arc<FieldDefinitionCacheInvalidationRuntime>);

impl FieldDefinitionCacheInvalidationHandle {
    fn new(cache: Arc<FieldDefinitionCache>, task: JoinHandle<()>) -> Self {
        Self(Arc::new(FieldDefinitionCacheInvalidationRuntime {
            cache,
            task: Mutex::new(Some(task)),
        }))
    }

    fn cache(&self) -> Arc<FieldDefinitionCache> {
        Arc::clone(&self.0.cache)
    }

    pub fn is_running(&self) -> bool {
        self.0
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    }

    fn abort(&self) {
        if let Some(task) = self
            .0
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            task.abort();
        }
    }

    pub(crate) fn take_task(&self) -> Option<JoinHandle<()>> {
        self.0
            .task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    #[cfg(test)]
    fn abort_for_test(&self) {
        self.abort();
    }
}

#[derive(Clone, Default)]
struct FieldDefinitionCacheStartLock(Arc<Mutex<()>>);

impl Default for FieldDefinitionCache {
    fn default() -> Self {
        Self::new()
    }
}

impl FieldDefinitionCache {
    pub fn new() -> Self {
        Self::with_max_weight(FIELD_DEFINITION_CACHE_MAX_WEIGHT_BYTES)
    }

    fn with_max_weight(max_weight_bytes: u64) -> Self {
        let inner = Cache::builder()
            .time_to_live(FIELD_DEFINITION_CACHE_TTL)
            .weigher(field_definition_entry_weight)
            .max_capacity(max_weight_bytes)
            .build();

        Self {
            inner,
            generations: Arc::new(Mutex::new(FieldDefinitionCacheGenerationState::default())),
        }
    }

    pub async fn get(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
    ) -> Option<Vec<FieldDefinitionView>> {
        let entry = self
            .inner
            .get(&(tenant_id, entity_type.to_string()))
            .await?;
        (entry.generation == self.generation(tenant_id, entity_type)).then_some(entry.rows)
    }

    #[tracing::instrument(skip(self, rows), fields(%tenant_id, %entity_type))]
    pub async fn set(&self, tenant_id: Uuid, entity_type: &str, rows: Vec<FieldDefinitionView>) {
        let generation = self.generation(tenant_id, entity_type);
        self.set_at_generation(tenant_id, entity_type, rows, generation)
            .await;
    }

    async fn set_at_generation(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        rows: Vec<FieldDefinitionView>,
        generation: u64,
    ) {
        self.inner
            .insert(
                (tenant_id, entity_type.to_string()),
                FieldDefinitionCacheEntry { generation, rows },
            )
            .await;
    }

    pub async fn invalidate(&self, tenant_id: Uuid, entity_type: &str) {
        let key = (tenant_id, entity_type.to_string());
        {
            let mut generations = self
                .generations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let must_advance_epoch = generations
                .keys
                .get(&key)
                .is_some_and(|token| *token == u32::MAX)
                || (!generations.keys.contains_key(&key)
                    && generations.keys.len() >= FIELD_DEFINITION_CACHE_MAX_GENERATION_KEYS);
            if must_advance_epoch {
                generations.cache_epoch = generations.cache_epoch.wrapping_add(1);
                generations.keys.clear();
            } else {
                let key_generation = generations.keys.entry(key.clone()).or_default();
                *key_generation += 1;
            }
        }
        self.inner.invalidate(&key).await;
    }

    /// Invalidate every cached schema after the event consumer reports lag.
    ///
    /// A lagged broadcast receiver has permanently skipped an unknown subset of
    /// field-definition changes. Keeping any entry at that point can serve an
    /// obsolete schema until TTL expiry, so the only safe recovery is a bounded
    /// full-cache invalidation.
    pub fn invalidate_all(&self) {
        {
            let mut generations = self
                .generations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            generations.cache_epoch = generations.cache_epoch.wrapping_add(1);
            generations.keys.clear();
        }
        self.inner.invalidate_all();
    }

    pub fn generation(&self, tenant_id: Uuid, entity_type: &str) -> u64 {
        let generations = self
            .generations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key_generation = generations
            .keys
            .get(&(tenant_id, entity_type.to_string()))
            .copied()
            .unwrap_or_default();
        ((generations.cache_epoch as u64) << 32) | u64::from(key_generation)
    }

    #[tracing::instrument(skip(self, rows), fields(%tenant_id, %entity_type, generation))]
    pub async fn set_if_generation(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        rows: Vec<FieldDefinitionView>,
        generation: u64,
    ) {
        if self.generation(tenant_id, entity_type) != generation {
            return;
        }

        // Tag the entry with the query's starting generation. If invalidation
        // wins during this async insert, `get` will reject the stale tag even
        // if the cache write completes after the physical invalidation.
        self.set_at_generation(tenant_id, entity_type, rows, generation)
            .await;
    }
}

fn field_definition_entry_weight(key: &(Uuid, String), entry: &FieldDefinitionCacheEntry) -> u32 {
    let mut weight = std::mem::size_of::<Uuid>()
        .saturating_add(key.1.len())
        .saturating_add(std::mem::size_of::<FieldDefinitionCacheEntry>());

    for row in &entry.rows {
        weight = weight
            .saturating_add(std::mem::size_of::<FieldDefinitionView>())
            .saturating_add(row.field_key.len())
            .saturating_add(row.field_type.len())
            .saturating_add(json_value_weight(&row.label))
            .saturating_add(row.description.as_ref().map_or(0, json_value_weight))
            .saturating_add(row.default_value.as_ref().map_or(0, json_value_weight))
            .saturating_add(row.validation.as_ref().map_or(0, json_value_weight))
            .saturating_add(row.created_at.len())
            .saturating_add(row.updated_at.len());
    }

    weight.clamp(1, u32::MAX as usize) as u32
}

fn json_value_weight(value: &serde_json::Value) -> usize {
    serde_json::to_vec(value)
        .map(|encoded| encoded.len())
        .unwrap_or(std::mem::size_of::<serde_json::Value>())
}

pub fn field_definition_cache_from_context(
    ctx: &ServerRuntimeContext,
    bus: EventBus,
) -> FieldDefinitionCache {
    ctx.shared_insert_if_absent(FieldDefinitionCacheStartLock::default());
    let start_lock = ctx
        .shared_get::<FieldDefinitionCacheStartLock>()
        .unwrap_or_default();
    let _start_guard = start_lock
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if ctx
        .shared_get::<crate::services::app_lifecycle::StopHandle>()
        .is_some_and(|stop| stop.is_stopping())
    {
        return ctx
            .shared_get::<SharedFieldDefinitionCache>()
            .map(|shared| (*shared.0).clone())
            .unwrap_or_default();
    }

    let cache = match ctx.shared_get::<FieldDefinitionCacheInvalidationHandle>() {
        Some(existing) if existing.is_running() => return (*existing.cache()).clone(),
        Some(existing) => {
            tracing::warn!(
                "Field definition cache invalidation consumer stopped; replacing runtime"
            );
            let cache = existing.cache();
            existing.abort();
            drop(existing);
            let _ = ctx.shared_take::<FieldDefinitionCacheInvalidationHandle>();
            cache
        }
        None => Arc::new(FieldDefinitionCache::new()),
    };

    let task = spawn_field_definition_cache_invalidation_consumer(bus, Arc::clone(&cache));
    let handle = FieldDefinitionCacheInvalidationHandle::new(Arc::clone(&cache), task);
    ctx.shared_insert(handle);
    ctx.shared_insert(SharedFieldDefinitionCache(Arc::clone(&cache)));

    (*cache).clone()
}

pub(crate) fn take_invalidation_task_for_shutdown(
    ctx: &ServerRuntimeContext,
) -> Option<JoinHandle<()>> {
    let start_lock = ctx.shared_get_or_insert_with(FieldDefinitionCacheStartLock::default);
    let _start_guard = start_lock
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ctx.shared_take::<FieldDefinitionCacheInvalidationHandle>()
        .and_then(|worker| worker.take_task())
}

fn spawn_field_definition_cache_invalidation_consumer(
    bus: EventBus,
    cache: Arc<FieldDefinitionCache>,
) -> JoinHandle<()> {
    // Subscribe before committing the runtime handle so no event can fall into
    // the startup gap. Later supervisor attempts create a fresh subscription.
    let first_receiver = Arc::new(Mutex::new(Some(bus.subscribe())));
    // This can also be a replacement of a terminated consumer. Subscribe
    // first, then fence every fill that may have started during the gap.
    cache.invalidate_all();
    let supervisor_cache = Arc::clone(&cache);
    tokio::spawn(supervise_field_definition_cache_invalidation(
        move || {
            let mut receiver = first_receiver
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .unwrap_or_else(|| bus.subscribe());
            let cache = Arc::clone(&cache);
            async move {
                let consumer_runtime =
                    EventConsumerRuntime::new(FIELD_DEFINITION_INVALIDATION_CHANNEL);
                consumer_runtime.restarted("startup");
                loop {
                    match receiver.recv().await {
                        Ok(envelope) => {
                            if let Some((tenant_id, entity_type)) =
                                flex::field_definition_cache_invalidation_target(&envelope.event)
                            {
                                cache.invalidate(tenant_id, entity_type).await;
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                            consumer_runtime.lagged(skipped);
                            cache.invalidate_all();
                            tracing::warn!(
                                skipped,
                                "Field definition cache invalidation consumer lagged; cleared all cached schemas"
                            );
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            consumer_runtime.closed();
                            return;
                        }
                    }
                }
            }
        },
        FIELD_DEFINITION_INVALIDATION_RESTART_DELAY,
        supervisor_cache,
    ))
}

async fn supervise_field_definition_cache_invalidation<F, Fut>(
    mut worker_factory: F,
    restart_delay: Duration,
    cache: Arc<FieldDefinitionCache>,
) where
    F: FnMut() -> Fut + Send,
    Fut: Future<Output = ()> + Send,
{
    let mut restarting = false;
    loop {
        let worker = match std::panic::catch_unwind(AssertUnwindSafe(&mut worker_factory)) {
            Ok(worker) => worker,
            Err(_) => {
                cache.invalidate_all();
                restarting = true;
                record_field_definition_consumer_restart("factory_panicked");
                tokio::time::sleep(restart_delay).await;
                continue;
            }
        };
        // The factory has subscribed before returning the new worker. Clear
        // again now: fills during backoff may have missed broadcast events.
        if restarting {
            cache.invalidate_all();
        }
        let outcome = AssertUnwindSafe(worker).catch_unwind().await;
        // A dropped receiver can have lost unknown invalidation targets.
        // Retire old entries and in-flight fill tokens before retry backoff.
        cache.invalidate_all();
        restarting = true;
        if outcome.is_err() {
            record_field_definition_consumer_restart("worker_panicked");
        } else {
            record_field_definition_consumer_restart("worker_exited");
        }
        tokio::time::sleep(restart_delay).await;
    }
}

fn record_field_definition_consumer_restart(reason: &'static str) {
    tracing::error!(
        reason,
        "Field definition cache invalidation consumer stopped; restarting"
    );
    rustok_telemetry::metrics::record_event_error(FIELD_DEFINITION_INVALIDATION_CHANNEL, reason);
}

#[async_trait]
impl flex::FieldDefinitionCachePort for FieldDefinitionCache {
    async fn get(&self, tenant_id: Uuid, entity_type: &str) -> Option<Vec<FieldDefinitionView>> {
        FieldDefinitionCache::get(self, tenant_id, entity_type).await
    }

    async fn set(&self, tenant_id: Uuid, entity_type: &str, rows: Vec<FieldDefinitionView>) {
        FieldDefinitionCache::set(self, tenant_id, entity_type, rows).await;
    }

    async fn invalidate(&self, tenant_id: Uuid, entity_type: &str) {
        FieldDefinitionCache::invalidate(self, tenant_id, entity_type).await;
    }

    async fn generation(&self, tenant_id: Uuid, entity_type: &str) -> Option<u64> {
        Some(FieldDefinitionCache::generation(
            self,
            tenant_id,
            entity_type,
        ))
    }

    async fn set_if_generation(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        rows: Vec<FieldDefinitionView>,
        generation: u64,
    ) {
        FieldDefinitionCache::set_if_generation(self, tenant_id, entity_type, rows, generation)
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FieldDefinitionCache, FieldDefinitionCacheEntry, FieldDefinitionCacheInvalidationHandle,
        field_definition_cache_from_context, field_definition_entry_weight,
        supervise_field_definition_cache_invalidation,
    };
    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use flex::FieldDefinitionView;
    use rustok_core::EventBus;
    use rustok_events::{DomainEvent, EventEnvelope};
    use sea_orm::Database;
    use serde_json::json;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::time::sleep;
    use uuid::Uuid;

    fn mock_view(field_key: &str) -> FieldDefinitionView {
        FieldDefinitionView {
            id: Uuid::new_v4(),
            field_key: field_key.to_string(),
            field_type: "text".to_string(),
            label: json!({"en": field_key}),
            description: None,
            is_localized: false,
            is_required: false,
            default_value: None,
            validation: None,
            position: 0,
            is_active: true,
            created_at: chrono::Utc::now().to_rfc3339(),
            updated_at: chrono::Utc::now().to_rfc3339(),
        }
    }

    #[test]
    fn entry_weight_accounts_for_dynamic_schema_payloads() {
        let tenant_id = Uuid::new_v4();
        let entry = FieldDefinitionCacheEntry {
            generation: 0,
            rows: vec![mock_view("nickname")],
        };
        let weight = field_definition_entry_weight(&(tenant_id, "user".to_string()), &entry);

        assert!(weight as usize >= "user".len() + "nickname".len());
    }

    #[tokio::test]
    async fn oversized_schema_is_not_retained_beyond_weight_budget() {
        let cache = FieldDefinitionCache::with_max_weight(128);
        let tenant_id = Uuid::new_v4();
        let mut row = mock_view("large");
        row.description = Some(json!({"en": "x".repeat(2_048)}));

        cache.set(tenant_id, "user", vec![row]).await;
        cache.inner.run_pending_tasks().await;

        assert!(cache.get(tenant_id, "user").await.is_none());
    }

    #[tokio::test]
    async fn cache_set_get_and_invalidate() {
        let cache = FieldDefinitionCache::new();
        let tenant_id = Uuid::new_v4();
        let entity_type = "user";

        cache
            .set(tenant_id, entity_type, vec![mock_view("nickname")])
            .await;

        let cached = cache.get(tenant_id, entity_type).await;
        assert!(cached.is_some());
        assert_eq!(cached.expect("cache entry")[0].field_key, "nickname");

        cache.invalidate(tenant_id, entity_type).await;
        assert!(cache.get(tenant_id, entity_type).await.is_none());
    }

    #[tokio::test]
    async fn invalidate_all_clears_every_tenant_schema() {
        let cache = FieldDefinitionCache::new();
        let first_tenant = Uuid::new_v4();
        let second_tenant = Uuid::new_v4();

        cache
            .set(first_tenant, "user", vec![mock_view("nickname")])
            .await;
        cache
            .set(second_tenant, "order", vec![mock_view("reference")])
            .await;

        cache.invalidate_all();

        assert!(cache.get(first_tenant, "user").await.is_none());
        assert!(cache.get(second_tenant, "order").await.is_none());
    }

    async fn assert_event_bus_invalidation_drops_cached_field_definitions(event: DomainEvent) {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("in-memory sqlite db should connect");
        let runtime_ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let bus = EventBus::default();
        let cache = field_definition_cache_from_context(&runtime_ctx, bus.clone());
        let (tenant_id, entity_type) = match &event {
            DomainEvent::FieldDefinitionCreated {
                tenant_id,
                entity_type,
                ..
            }
            | DomainEvent::FieldDefinitionUpdated {
                tenant_id,
                entity_type,
                ..
            }
            | DomainEvent::FieldDefinitionDeleted {
                tenant_id,
                entity_type,
                ..
            } => (*tenant_id, entity_type.clone()),
            _ => panic!("test helper expects a FieldDefinition event"),
        };

        cache
            .set(tenant_id, &entity_type, vec![mock_view("nickname")])
            .await;
        assert!(cache.get(tenant_id, &entity_type).await.is_some());

        bus.publish_envelope(EventEnvelope::new(tenant_id, None, event))
            .expect("field definition event should publish");

        for _ in 0..20 {
            if cache.get(tenant_id, &entity_type).await.is_none() {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }

        panic!("cache entry should be invalidated after field definition event");
    }

    #[tokio::test]
    async fn event_bus_invalidation_drops_cached_field_definitions_on_create() {
        let tenant_id = Uuid::new_v4();
        assert_event_bus_invalidation_drops_cached_field_definitions(
            DomainEvent::FieldDefinitionCreated {
                tenant_id,
                entity_type: "user".to_string(),
                field_key: "nickname".to_string(),
                field_type: "text".to_string(),
            },
        )
        .await;
    }

    #[tokio::test]
    async fn event_bus_invalidation_drops_cached_field_definitions_on_update() {
        let tenant_id = Uuid::new_v4();
        assert_event_bus_invalidation_drops_cached_field_definitions(
            DomainEvent::FieldDefinitionUpdated {
                tenant_id,
                entity_type: "user".to_string(),
                field_key: "nickname".to_string(),
            },
        )
        .await;
    }

    #[tokio::test]
    async fn event_bus_invalidation_drops_cached_field_definitions_on_delete() {
        let tenant_id = Uuid::new_v4();
        assert_event_bus_invalidation_drops_cached_field_definitions(
            DomainEvent::FieldDefinitionDeleted {
                tenant_id,
                entity_type: "user".to_string(),
                field_key: "nickname".to_string(),
            },
        )
        .await;
    }

    #[tokio::test]
    async fn invalidation_handle_reports_terminal_worker() {
        let cache = Arc::new(FieldDefinitionCache::new());
        let handle = FieldDefinitionCacheInvalidationHandle::new(
            cache,
            tokio::spawn(async { std::future::pending::<()>().await }),
        );
        assert!(handle.is_running());
        handle.abort_for_test();
        tokio::task::yield_now().await;
        assert!(!handle.is_running());
    }

    #[tokio::test]
    async fn invalidation_supervisor_restarts_after_panic() {
        let cache = Arc::new(FieldDefinitionCache::new());
        let tenant_id = Uuid::new_v4();
        cache.set(tenant_id, "user", vec![mock_view("stale")]).await;
        let initial = cache.generation(tenant_id, "user");
        let attempts = Arc::new(AtomicUsize::new(0));
        let worker_attempts = Arc::clone(&attempts);
        let worker_cache = Arc::clone(&cache);
        let (restarted_tx, restarted_rx) = tokio::sync::oneshot::channel();
        let mut restarted_tx = Some(restarted_tx);
        let supervisor = tokio::spawn(supervise_field_definition_cache_invalidation(
            move || {
                let attempt = worker_attempts.fetch_add(1, Ordering::SeqCst);
                let cache = Arc::clone(&worker_cache);
                // Sample the token before the supervisor clears after the
                // replacement factory returns (the subscription boundary).
                let before_restart_clear = cache.generation(tenant_id, "user");
                let ready = if attempt == 0 {
                    None
                } else {
                    restarted_tx.take()
                };
                async move {
                    if attempt == 0 {
                        panic!("field definition invalidation regression fixture");
                    }
                    if let Some(ready) = ready {
                        ready
                            .send((before_restart_clear, cache.generation(tenant_id, "user")))
                            .expect("notify replacement worker generation");
                    }
                    std::future::pending::<()>().await;
                }
            },
            Duration::from_millis(1),
            Arc::clone(&cache),
        ));

        let (after_failure, after_resubscribe) =
            tokio::time::timeout(Duration::from_secs(1), restarted_rx)
                .await
                .expect("field definition invalidation supervisor should restart worker")
                .expect("replacement worker reports its generation");
        assert_ne!(initial, after_failure, "failure must fence old fills");
        assert_ne!(
            after_failure, after_resubscribe,
            "restart must fence gap fills"
        );
        cache
            .set_if_generation(tenant_id, "user", vec![mock_view("gap")], after_failure)
            .await;
        assert!(cache.get(tenant_id, "user").await.is_none());
        supervisor.abort();
    }

    #[tokio::test]
    async fn replacing_terminated_invalidation_consumer_fences_cached_schemas() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let bus = EventBus::default();
        let cache = field_definition_cache_from_context(&ctx, bus.clone());
        let tenant_id = Uuid::new_v4();
        let handle = ctx
            .shared_get::<FieldDefinitionCacheInvalidationHandle>()
            .expect("invalidation consumer registered");
        handle.abort_for_test();
        tokio::time::timeout(Duration::from_secs(1), async {
            while handle.is_running() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("old consumer exits");
        let gap_generation = cache.generation(tenant_id, "user");
        cache.set(tenant_id, "user", vec![mock_view("gap")]).await;
        assert!(cache.get(tenant_id, "user").await.is_some());

        let replacement = field_definition_cache_from_context(&ctx, bus);
        assert_ne!(replacement.generation(tenant_id, "user"), gap_generation);
        assert!(cache.get(tenant_id, "user").await.is_none());
        assert!(replacement.get(tenant_id, "user").await.is_none());
        let task = super::take_invalidation_task_for_shutdown(&ctx)
            .expect("replacement task remains registered");
        task.abort();
        drop(task.await);
    }

    #[tokio::test]
    async fn targeted_invalidation_keeps_unrelated_cache_entries_valid() {
        let cache = FieldDefinitionCache::new();
        let tenant_id = Uuid::new_v4();
        let generation = cache.generation(tenant_id, "product");
        cache
            .set_if_generation(tenant_id, "product", vec![mock_view("sku")], generation)
            .await;

        cache.invalidate(tenant_id, "user").await;

        assert_eq!(
            cache
                .get(tenant_id, "product")
                .await
                .expect("unrelated entry remains valid")[0]
                .field_key,
            "sku"
        );
    }

    #[tokio::test]
    async fn invalidate_all_advances_generation_for_an_unseen_cache_key() {
        let cache = FieldDefinitionCache::new();
        let tenant_id = Uuid::new_v4();
        let initial_generation = cache.generation(tenant_id, "user");

        cache.invalidate_all();

        let current_generation = cache.generation(tenant_id, "user");
        assert_ne!(current_generation, initial_generation);
        // Model a delayed DB query whose cache insert completes after the
        // full-cache invalidation has already run.
        cache
            .set_at_generation(
                tenant_id,
                "user",
                vec![mock_view("stale")],
                initial_generation,
            )
            .await;
        assert!(cache.get(tenant_id, "user").await.is_none());
    }

    #[tokio::test]
    async fn set_if_generation_rejects_stale_write_after_invalidation() {
        let cache = FieldDefinitionCache::new();
        let tenant_id = Uuid::new_v4();
        let initial_gen = cache.generation(tenant_id, "user");

        // Concurrent invalidation happens while a DB query was in-flight
        cache.invalidate(tenant_id, "user").await;

        // In-flight DB query finishes with old data and tries to write with initial_gen
        cache
            .set_if_generation(tenant_id, "user", Vec::new(), initial_gen)
            .await;

        // Cache must still be empty because the stale fill was rejected
        assert!(cache.get(tenant_id, "user").await.is_none());

        // A fill with the current generation succeeds
        let current_gen = cache.generation(tenant_id, "user");
        cache
            .set_if_generation(tenant_id, "user", Vec::new(), current_gen)
            .await;
        assert!(cache.get(tenant_id, "user").await.is_some());
    }
}
