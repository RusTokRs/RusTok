use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("apps/server should live under workspace root")
        .to_path_buf()
}

fn source(relative: &str) -> String {
    let path = repo_root().join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
}

#[test]
fn tenant_locale_cache_is_weighted_coalesced_and_registered_atomically() {
    let locale = source("apps/server/src/middleware/locale.rs");
    for required in [
        "ensure_cache_service(ctx)",
        "service.snapshot_cache(",
        "tenant_locale_entry_weight,",
        "TENANT_LOCALE_CACHE_MAX_WEIGHT_BYTES",
        ".try_get_with(",
        "ctx.shared_get_or_insert_with(|| Arc::new(TenantLocaleCache::new(&service)))",
        "ctx.shared_get::<Arc<TenantLocaleCache>>()",
    ] {
        assert!(
            locale.contains(required),
            "tenant locale cache must retain {required}"
        );
    }
    assert!(!locale.contains("LocalCache::"));
}
