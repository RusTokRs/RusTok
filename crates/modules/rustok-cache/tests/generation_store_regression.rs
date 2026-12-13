use rustok_cache::CacheService;

#[tokio::test]
async fn cache_service_generation_handles_share_trusted_local_snapshots() {
    // Explicit memory authority, not an unavailable required Redis target.
    let service = CacheService::from_mode(rustok_cache::CacheDeploymentMode::Memory, None);
    let first = service.namespace_generations();
    let second = service.namespace_generations();

    first.seed_local("tenant-generation-regression", 7).unwrap();

    let observed = second.read("tenant-generation-regression").await.unwrap();
    assert_eq!(observed.value(), 7);
    assert_eq!(second.local_snapshot_count(), 1);
}
