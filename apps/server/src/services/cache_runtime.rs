use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use rustok_cache::CacheService;
use uuid::Uuid;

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

/// Process-local admission fence for tenant-scoped typed caches.
///
/// Each cache instance owns its own fence; unrelated owner mutations must
/// not share a token. Tokens are not Redis namespace generations and must
/// never be used as shared backend keys. The bounded registry rotates the
/// default token before forgetting a tenant and fails closed on exhaustion.
#[derive(Clone)]
pub(crate) struct TenantCacheVersions {
    state: Arc<Mutex<TenantCacheVersionState>>,
    max_tenants: usize,
}

struct TenantCacheVersionState {
    next: u64,
    default: u64,
    tenants: HashMap<Uuid, u64>,
    exhausted: bool,
}

/// A tenant invalidation publishes its new token synchronously. The caller
/// can then discard the previous entry or clear all physical local entries.
pub(crate) struct TenantCacheInvalidation {
    pub old_version: Option<u64>,
    pub clear_all: bool,
}

impl TenantCacheVersions {
    pub(crate) fn new(max_tenants: usize) -> Self {
        Self {
            state: Arc::new(Mutex::new(TenantCacheVersionState {
                next: 1,
                default: 1,
                tenants: HashMap::new(),
                exhausted: false,
            })),
            max_tenants: max_tenants.max(1),
        }
    }

    pub(crate) fn token(&self, tenant_id: Uuid) -> Option<u64> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .token(tenant_id)
    }

    pub(crate) fn invalidate(&self, tenant_id: Uuid) -> TenantCacheInvalidation {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let old_version = state.token(tenant_id);
        let Some(next) = state.advance() else {
            return TenantCacheInvalidation {
                old_version,
                clear_all: true,
            };
        };
        let clear_all =
            !state.tenants.contains_key(&tenant_id) && state.tenants.len() >= self.max_tenants;
        if clear_all {
            state.default = next;
            state.tenants.clear();
        }
        state.tenants.insert(tenant_id, next);
        TenantCacheInvalidation {
            old_version,
            clear_all,
        }
    }

    pub(crate) fn invalidate_all(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(next) = state.advance() {
            state.default = next;
        }
        state.tenants.clear();
    }

    #[cfg(test)]
    pub(crate) fn tracked_tenants(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .tenants
            .len()
    }

    #[cfg(test)]
    pub(crate) fn exhaust_versions(&self) {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next = u64::MAX;
    }
}

impl TenantCacheVersionState {
    fn token(&self, tenant_id: Uuid) -> Option<u64> {
        if self.exhausted {
            return None;
        }
        Some(
            self.tenants
                .get(&tenant_id)
                .copied()
                .unwrap_or(self.default),
        )
    }

    fn advance(&mut self) -> Option<u64> {
        if self.exhausted {
            return None;
        }
        match self.next.checked_add(1) {
            Some(next) => {
                self.next = next;
                Some(next)
            }
            None => {
                self.exhausted = true;
                self.tenants.clear();
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{TenantCacheVersions, ensure_cache_service};
    use uuid::Uuid;

    #[test]
    fn local_tenant_fences_share_clones_but_not_independent_caches() {
        let locale = TenantCacheVersions::new(1);
        let channel = TenantCacheVersions::new(1);
        let clone = locale.clone();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let initial = locale.token(first);
        let receipt = clone.invalidate(first);
        assert_eq!(receipt.old_version, initial);
        assert!(!receipt.clear_all);
        let first_changed = locale.token(first);
        assert_ne!(first_changed, initial);
        assert_eq!(channel.token(first), initial);

        let receipt = locale.invalidate(second);
        assert!(receipt.clear_all);
        assert_eq!(locale.tracked_tenants(), 1);
        assert_ne!(locale.token(first), first_changed);
        assert_ne!(locale.token(first), initial);

        locale.exhaust_versions();
        assert!(clone.invalidate(first).clear_all);
        assert_eq!(locale.token(first), None);
        locale.invalidate_all();
        assert_eq!(clone.token(second), None);
        assert_eq!(channel.token(first), initial);
    }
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
