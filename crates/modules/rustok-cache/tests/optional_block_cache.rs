use std::{cell::Cell, time::Duration};

use rustok_cache::{CacheDeploymentMode, CacheService};
use rustok_cache_ports::CacheBackend;

struct BlockOwner {
    titles: [&'static str; 2],
    reads: Cell<usize>,
}

impl BlockOwner {
    fn read(&self, tenant: usize) -> String {
        self.reads.set(self.reads.get() + 1);
        self.titles[tenant].to_owned()
    }
}

fn cache_key(tenant: usize) -> String {
    format!("tenant:{tenant}:block:title")
}

async fn render_block(
    owner: &BlockOwner,
    tenant: usize,
    cache: Option<&dyn CacheBackend>,
) -> String {
    let key = cache_key(tenant);
    if let Some(cache) = cache
        && let Some(value) = cache.get(&key).await.expect("healthy test backend")
    {
        return String::from_utf8(value).expect("fixture stores UTF-8 titles");
    }

    let title = owner.read(tenant);
    if let Some(cache) = cache {
        cache
            .set(key, title.as_bytes().to_vec())
            .await
            .expect("healthy test backend");
    }
    title
}

async fn exercise_block(cache: Option<&dyn CacheBackend>) {
    let mut owner = BlockOwner {
        titles: ["Tenant A title", "Tenant B title"],
        reads: Cell::new(0),
    };

    for _ in 0..2 {
        assert_eq!(render_block(&owner, 0, cache).await, "Tenant A title");
        assert_eq!(render_block(&owner, 1, cache).await, "Tenant B title");
    }
    let before_update = if cache.is_some() { 2 } else { 4 };
    assert_eq!(owner.reads.get(), before_update);

    owner.titles[0] = "Tenant A updated";
    if let Some(cache) = cache {
        cache.invalidate(&cache_key(0)).await.unwrap();
    }
    for _ in 0..2 {
        assert_eq!(render_block(&owner, 0, cache).await, "Tenant A updated");
        assert_eq!(render_block(&owner, 1, cache).await, "Tenant B title");
    }
    assert_eq!(owner.reads.get(), if cache.is_some() { 3 } else { 8 });
}

#[tokio::test]
async fn block_reads_from_the_owner_without_cache() {
    exercise_block(None).await;
}

#[tokio::test]
async fn memory_cache_reduces_reads_without_changing_the_block() {
    let service = CacheService::from_mode(CacheDeploymentMode::Memory, None);
    let backend = service.memory_backend(Duration::from_secs(60), 16);
    exercise_block(Some(backend.as_ref())).await;
}

#[cfg(feature = "redis-cache")]
#[tokio::test]
#[ignore = "requires isolated Redis via RUSTOK_CACHE_REAL_REDIS_URL"]
async fn redis_cache_reduces_reads_without_changing_the_block() {
    let url = std::env::var("RUSTOK_CACHE_REAL_REDIS_URL")
        .expect("the Redis contract test requires an explicitly supplied isolated instance");
    let service = CacheService::from_mode(CacheDeploymentMode::Redis, Some(&url));
    let namespace = format!("cache-contract-block-{}", uuid::Uuid::new_v4());
    let backend = service
        .backend(&namespace, Duration::from_secs(60), 16)
        .await;
    backend
        .health()
        .await
        .expect("Redis backend must be healthy");
    exercise_block(Some(backend.as_ref())).await;
}
