use rustok_cache::CacheService;

use crate::services::server_runtime_context::ServerRuntimeContext;

use crate::services::channel_cache_invalidation::CHANNEL_RESOLUTION_INVALIDATION_CHANNEL;
use crate::services::rbac_cache_invalidation::RBAC_PERMISSION_INVALIDATION_CHANNEL;
use crate::services::tenant_cache_generation::TENANT_CACHE_GENERATION_CHANNEL;

// Tenant locale shares the tenant generation channel; its own recovery
// acknowledgement remains independent. Declare coverage in memory mode too.
const CACHE_CANDIDATE_INVALIDATION_CHANNELS: &[&str] = &[
    CHANNEL_RESOLUTION_INVALIDATION_CHANNEL,
    RBAC_PERMISSION_INVALIDATION_CHANNEL,
    TENANT_CACHE_GENERATION_CHANNEL,
];

/// Return the cache service owned by this `ServerRuntimeContext`.
///
/// Clones of one context share the same local invalidation bus and Redis
/// client; independent contexts retain separate cache-service ownership.
pub fn ensure_cache_service(ctx: &ServerRuntimeContext) -> CacheService {
    let stop = crate::services::stop_handle::StopHandle::ensure(ctx);
    ctx.shared_get_or_insert_with(|| {
        let settings = &ctx.settings().cache;
        let cache = CacheService::from_mode_with_candidate_channels(
            settings.mode,
            settings.redis_url.as_deref(),
            CACHE_CANDIDATE_INVALIDATION_CHANNELS,
        );
        if stop.is_stopping() {
            cache.retire_value_backends();
        }
        cache
    })
}

#[cfg(test)]
mod tests {
    use super::ensure_cache_service;

    use crate::common::settings::RustokSettings;
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use rustok_cache::CacheService;
    use rustok_migrations::SqliteTestMigrator as Migrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;

    #[tokio::test]
    async fn cache_service_created_after_shutdown_has_no_value_backend_admission() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        crate::services::stop_handle::StopHandle::ensure(&ctx)
            .stop()
            .await;
        let cache = ensure_cache_service(&ctx);
        assert!(cache.value_backends_retired());
        let backend = cache
            .backend("after-stop", std::time::Duration::from_secs(30), 8)
            .await;
        assert!(backend.health().await.is_err());
        assert_eq!(cache.shared_backend_registry_len(), 0);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_initialization_uses_only_the_registered_cache_bus() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(16));
        let mut tasks = Vec::new();
        for _ in 0..16 {
            let ctx = ctx.clone();
            let barrier = barrier.clone();
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                ensure_cache_service(&ctx)
            }));
        }
        let mut services = Vec::new();
        for task in tasks {
            services.push(task.await.expect("cache initializer joins"));
        }
        let registered = ctx.shared_get::<CacheService>().expect("registered cache");
        let receiver = registered.invalidations().subscribe_local();
        for service in services {
            assert!(receiver.same_channel(&service.invalidations().subscribe_local()));
        }

        let other_ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            RustokSettings::default(),
        );
        let other = ensure_cache_service(&other_ctx);
        assert!(!receiver.same_channel(&other.invalidations().subscribe_local()));
    }

    #[tokio::test]
    async fn repeated_initialization_reuses_shared_invalidation_bus() {
        let db = setup_test_db_with_migrations::<Migrator>().await;
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let first = ensure_cache_service(&ctx);
        let mut subscriber = first
            .invalidations()
            .subscribe_local_channel("cache-runtime-test");
        let second = ensure_cache_service(&ctx);

        let outcome = second
            .publish_invalidation(rustok_cache::CacheInvalidationMessage::new(
                "cache-runtime-test",
                "cache-runtime-test-key",
            ))
            .await
            .expect("publish invalidation failed");
        assert_eq!(outcome.local_subscribers, 1);
        assert_eq!(
            subscriber.recv().await.unwrap().key,
            "cache-runtime-test-key"
        );
        assert!(ctx.shared_get::<CacheService>().is_some());
    }
}
