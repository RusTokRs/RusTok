use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    extract::{Request, State},
    http::{HeaderValue, header::CONTENT_LANGUAGE},
    middleware::Next,
    response::{IntoResponse, Response},
};
use moka::future::Cache;
use rustok_api::{
    PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, request::resolve_request_locale,
};
use rustok_core::i18n::Locale;
use rustok_tenant::{TenantLocalePolicyPort, TenantService};
use rustok_web::HttpError;
use uuid::Uuid;

use crate::context::TenantContextExt;
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::tenant_locale_generation::TenantLocaleGenerationListenerHandle;

const TENANT_LOCALE_CACHE_TTL: Duration = Duration::from_secs(60);
const TENANT_LOCALE_CACHE_MAX_WEIGHT_BYTES: u64 = 8 * 1024 * 1024;
const TENANT_LOCALE_PORT_TIMEOUT: Duration = Duration::from_secs(2);
const TENANT_LOCALE_CACHE_READ_ATTEMPTS: usize = 3;
const TENANT_LOCALE_CACHE_MAX_TENANT_VERSIONS: usize = 16 * 1024;

#[derive(Debug, Clone)]
struct TenantLocaleRecord {
    locale: String,
    is_enabled: bool,
    is_default: bool,
    fallback_locale: Option<String>,
}

#[derive(Debug)]
struct TenantLocaleSnapshot {
    default_locale: String,
    locales: Vec<TenantLocaleRecord>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TenantLocaleCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub db_queries: u64,
    pub invalidations: u64,
    pub entries: u64,
}

#[derive(Clone)]
struct TenantLocaleCacheVersionState {
    next_version: u64,
    default_version: u64,
    tenant_versions: HashMap<Uuid, u64>,
    exhausted: bool,
}

impl Default for TenantLocaleCacheVersionState {
    fn default() -> Self {
        Self {
            next_version: 1,
            default_version: 1,
            tenant_versions: HashMap::new(),
            exhausted: false,
        }
    }
}

impl TenantLocaleCacheVersionState {
    fn token(&self, tenant_id: Uuid) -> Option<u64> {
        if self.exhausted {
            return None;
        }
        Some(
            self.tenant_versions
                .get(&tenant_id)
                .copied()
                .unwrap_or(self.default_version),
        )
    }

    fn invalidate(&mut self, tenant_id: Uuid, maximum_tenants: usize) -> bool {
        if self.exhausted {
            return true;
        }

        let Some(next_version) = self.next_version.checked_add(1) else {
            self.exhausted = true;
            self.tenant_versions.clear();
            return true;
        };
        self.next_version = next_version;

        if !self.tenant_versions.contains_key(&tenant_id)
            && self.tenant_versions.len() >= maximum_tenants.max(1)
        {
            self.default_version = next_version;
            self.tenant_versions.clear();
            self.tenant_versions.insert(tenant_id, next_version);
            return true;
        }

        self.tenant_versions.insert(tenant_id, next_version);
        false
    }

    fn invalidate_all(&mut self) {
        if self.exhausted {
            self.tenant_versions.clear();
            return;
        }

        let Some(next_version) = self.next_version.checked_add(1) else {
            self.exhausted = true;
            self.tenant_versions.clear();
            return;
        };
        self.next_version = next_version;
        self.default_version = next_version;
        self.tenant_versions.clear();
    }
}

#[derive(Debug, Clone, Eq, Hash, PartialEq)]
struct TenantLocaleCacheKey {
    tenant_id: Uuid,
    version: u64,
}

#[derive(Clone)]
struct TenantLocaleCache {
    cache: Cache<TenantLocaleCacheKey, Arc<TenantLocaleSnapshot>>,
    versions: Arc<Mutex<TenantLocaleCacheVersionState>>,
    max_tenant_versions: usize,
    hits: Arc<AtomicU64>,
    misses: Arc<AtomicU64>,
    db_queries: Arc<AtomicU64>,
    invalidations: Arc<AtomicU64>,
}

impl TenantLocaleCache {
    fn new() -> Self {
        Self::with_max_weight(TENANT_LOCALE_CACHE_MAX_WEIGHT_BYTES)
    }

    fn with_max_weight(max_weight_bytes: u64) -> Self {
        Self::with_limits(max_weight_bytes, TENANT_LOCALE_CACHE_MAX_TENANT_VERSIONS)
    }

    fn with_limits(max_weight_bytes: u64, max_tenant_versions: usize) -> Self {
        Self {
            cache: Cache::builder()
                .time_to_live(TENANT_LOCALE_CACHE_TTL)
                .weigher(tenant_locale_entry_weight)
                .max_capacity(max_weight_bytes)
                .build(),
            hits: Arc::new(AtomicU64::new(0)),
            misses: Arc::new(AtomicU64::new(0)),
            db_queries: Arc::new(AtomicU64::new(0)),
            versions: Arc::new(Mutex::new(TenantLocaleCacheVersionState::default())),
            max_tenant_versions,
            invalidations: Arc::new(AtomicU64::new(0)),
        }
    }

    fn tenant_version(&self, tenant_id: Uuid) -> Option<u64> {
        self.versions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .token(tenant_id)
    }

    fn cache_key(&self, tenant_id: Uuid, version: u64) -> TenantLocaleCacheKey {
        TenantLocaleCacheKey { tenant_id, version }
    }

    async fn get(&self, tenant_id: Uuid) -> Option<Arc<TenantLocaleSnapshot>> {
        let Some(version) = self.tenant_version(tenant_id) else {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        let cached = self.cache.get(&self.cache_key(tenant_id, version)).await;
        // An invalidation may have advanced the token while the cache lookup
        // was pending. A hit is only admissible under its original token.
        let cached = cached.filter(|_| self.tenant_version(tenant_id) == Some(version));
        if cached.is_some() {
            self.hits.fetch_add(1, Ordering::Relaxed);
        } else {
            self.misses.fetch_add(1, Ordering::Relaxed);
        }
        cached
    }

    async fn get_or_load(
        &self,
        ctx: &ServerRuntimeContext,
        tenant_id: Uuid,
    ) -> Result<Arc<TenantLocaleSnapshot>, sea_orm::DbErr> {
        self.get_or_load_with(
            tenant_id,
            || {
                ctx.shared_get::<TenantLocaleGenerationListenerHandle>()
                    .is_none_or(|handle| handle.is_ready())
            },
            || load_tenant_locales(ctx, tenant_id),
        )
        .await
    }

    async fn get_or_load_with<F, Fut>(
        &self,
        tenant_id: Uuid,
        cache_usable: impl Fn() -> bool,
        mut load: F,
    ) -> Result<Arc<TenantLocaleSnapshot>, sea_orm::DbErr>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<TenantLocaleSnapshot, sea_orm::DbErr>>,
    {
        for _ in 0..TENANT_LOCALE_CACHE_READ_ATTEMPTS {
            let before = self.tenant_version(tenant_id);
            let cached_version = before.filter(|_| cache_usable());

            let result = if let Some(version) = cached_version {
                if let Some(locales) = self.get(tenant_id).await {
                    if self.tenant_version(tenant_id) == before && cache_usable() {
                        return Ok(locales);
                    }
                    continue;
                }

                // Do not start a cache fill after observing a lost fence.
                if self.tenant_version(tenant_id) != before || !cache_usable() {
                    continue;
                }
                self.cache
                    .try_get_with(self.cache_key(tenant_id, version), async {
                        self.record_db_query();
                        load().await.map(Arc::new)
                    })
                    .await
                    .map_err(|error| {
                        sea_orm::DbErr::Custom(format!("tenant locale cache load failed: {error}"))
                    })
            } else {
                // A registered but unready listener, or exhausted versions,
                // cannot vouch for a cached snapshot. Read the owner directly
                // without populating the cache.
                self.misses.fetch_add(1, Ordering::Relaxed);
                self.record_db_query();
                load().await.map(Arc::new)
            };

            // Fence cached hits, coalesced fills and direct owner reads against
            // observed local invalidation. Cached results also require a ready
            // listener at completion.
            if self.tenant_version(tenant_id) != before
                || (cached_version.is_some() && !cache_usable())
            {
                continue;
            }
            return result;
        }

        Err(sea_orm::DbErr::Custom(
            "tenant locale policy changed during repeated cache reads".to_string(),
        ))
    }

    async fn invalidate(&self, tenant_id: Uuid) {
        self.invalidations.fetch_add(1, Ordering::Relaxed);

        let (old_version, invalidate_all) = {
            let mut versions = self
                .versions
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let old_version = versions.token(tenant_id);
            let invalidate_all = versions.invalidate(tenant_id, self.max_tenant_versions);
            (old_version, invalidate_all)
        };

        if invalidate_all {
            self.cache.invalidate_all();
            self.cache.run_pending_tasks().await;
            return;
        }

        if let Some(old_version) = old_version {
            self.cache
                .invalidate(&self.cache_key(tenant_id, old_version))
                .await;
            self.cache.run_pending_tasks().await;
        }
    }

    async fn invalidate_all(&self) {
        self.invalidations.fetch_add(1, Ordering::Relaxed);
        self.versions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .invalidate_all();
        self.cache.invalidate_all();
        self.cache.run_pending_tasks().await;
    }

    #[cfg(test)]
    fn tracked_tenant_versions(&self) -> usize {
        self.versions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .tenant_versions
            .len()
    }

    #[cfg(test)]
    fn exhaust_versions(&self) {
        let mut versions = self
            .versions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        versions.next_version = u64::MAX;
    }

    fn record_db_query(&self) {
        self.db_queries.fetch_add(1, Ordering::Relaxed);
    }

    fn stats(&self) -> TenantLocaleCacheStats {
        TenantLocaleCacheStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            db_queries: self.db_queries.load(Ordering::Relaxed),
            invalidations: self.invalidations.load(Ordering::Relaxed),
            entries: self.cache.entry_count(),
        }
    }
}

fn tenant_locale_entry_weight(
    _key: &TenantLocaleCacheKey,
    policy: &Arc<TenantLocaleSnapshot>,
) -> u32 {
    let mut weight = std::mem::size_of::<TenantLocaleCacheKey>()
        .saturating_add(std::mem::size_of::<Arc<TenantLocaleSnapshot>>())
        .saturating_add(std::mem::size_of::<TenantLocaleSnapshot>())
        .saturating_add(policy.default_locale.len());
    for locale in &policy.locales {
        weight = weight
            .saturating_add(std::mem::size_of::<TenantLocaleRecord>())
            .saturating_add(locale.locale.len())
            .saturating_add(locale.fallback_locale.as_ref().map_or(0, String::len));
    }
    weight.clamp(1, u32::MAX as usize) as u32
}

fn tenant_locale_cache(ctx: &ServerRuntimeContext) -> Arc<TenantLocaleCache> {
    if let Some(existing) = ctx.shared_get::<Arc<TenantLocaleCache>>() {
        existing
    } else {
        let candidate = Arc::new(TenantLocaleCache::new());
        if ctx.shared_insert_if_absent(candidate.clone()) {
            candidate
        } else {
            ctx.shared_get::<Arc<TenantLocaleCache>>()
                .unwrap_or(candidate)
        }
    }
}

pub async fn resolve_locale(
    State(ctx): State<ServerRuntimeContext>,
    request: Request,
    next: Next,
) -> Result<Response, axum::http::StatusCode> {
    let (mut parts, body) = request.into_parts();
    let tenant_context = parts.extensions.tenant_context().cloned();
    let mut resolved = resolve_request_locale(
        &parts,
        tenant_context
            .as_ref()
            .map(|tenant| tenant.default_locale.as_str()),
    );

    tracing::debug!(
        path_group = super::http_stack::trace_path_family(parts.uri.path()),
        "locale::resolve_locale entry"
    );
    if let Some(tenant) = tenant_context.as_ref() {
        let (effective, admission) = match resolve_tenant_locale_snapshot(
            &ctx,
            tenant.id,
            resolved.requested_locale.as_deref(),
        )
        .await
        {
            Ok(snapshot) => snapshot,
            Err(_error) => {
                tracing::error!(
                    tenant_id = %tenant.id,
                    error_code = "tenant_locale_cache_lookup_failed",
                    "Tenant locale policy lookup failed"
                );
                return Ok(
                    HttpError::internal("Failed to resolve tenant locale policy").into_response(),
                );
            }
        };
        resolved.effective_locale = effective;
        parts.extensions.insert(admission);
    }

    let locale = Locale::parse(&resolved.effective_locale).unwrap_or_default();
    parts.extensions.insert(resolved.clone());
    parts.extensions.insert(locale);

    tracing::debug!(path_group = super::http_stack::trace_path_family(parts.uri.path()), effective_locale = %resolved.effective_locale, "locale::resolve_locale calling next");
    let request = Request::from_parts(parts, body);
    let mut response = next.run(request).await;
    if let Ok(value) = HeaderValue::from_str(&resolved.effective_locale) {
        response.headers_mut().insert(CONTENT_LANGUAGE, value);
    }
    Ok(response)
}

/// HTTP requests and deferred GraphQL handshakes use the same policy generation
/// for both the requested language and the site default used for owner reads.
pub(crate) async fn resolve_tenant_locale_snapshot(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    requested: Option<&str>,
) -> Result<(String, rustok_api::SiteLocaleAdmission), sea_orm::DbErr> {
    let policy = get_tenant_locales_cached(ctx, tenant_id).await?;
    Ok(locale_snapshot(&policy, requested))
}

fn locale_snapshot(
    policy: &TenantLocaleSnapshot,
    requested: Option<&str>,
) -> (String, rustok_api::SiteLocaleAdmission) {
    let locales = &policy.locales;
    let tenant_default = policy.default_locale.as_str();
    // The default is independent of the requested language, including older
    // sites without explicit locale policy rows.
    let site_default = policy.default_locale.clone();
    let effective = requested
        .and_then(rustok_api::normalize_locale_tag)
        .map_or_else(
            || site_default.clone(),
            |locale| constrain_locale_to_tenant(Some(&locale), locales, tenant_default),
        );
    let admission = rustok_api::SiteLocaleAdmission::new(
        locales
            .iter()
            .filter(|row| row.is_enabled)
            .map(|row| row.locale.as_str()),
        site_default,
    );
    (effective, admission)
}

async fn get_tenant_locales_cached(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
) -> Result<Arc<TenantLocaleSnapshot>, sea_orm::DbErr> {
    tenant_locale_cache(ctx).get_or_load(ctx, tenant_id).await
}

pub async fn invalidate_tenant_locale_cache(ctx: &ServerRuntimeContext, tenant_id: Uuid) {
    tenant_locale_cache(ctx).invalidate(tenant_id).await;
}

pub async fn tenant_locale_cache_stats(ctx: &ServerRuntimeContext) -> TenantLocaleCacheStats {
    ctx.shared_get::<Arc<TenantLocaleCache>>()
        .map(|cache| cache.stats())
        .unwrap_or_default()
}

async fn load_tenant_locales(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
) -> Result<TenantLocaleSnapshot, sea_orm::DbErr> {
    let service = TenantService::new(ctx.db_clone());
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("rustok-server.locale-resolver"),
        PLATFORM_FALLBACK_LOCALE,
        format!("tenant-locale-policy:{tenant_id}"),
    )
    .with_deadline(TENANT_LOCALE_PORT_TIMEOUT);
    let policy = service.read_locale_policy(context).await.map_err(|error| {
        sea_orm::DbErr::Custom(format!(
            "tenant locale policy port failed [{}]: {}",
            error.code, error.message
        ))
    })?;

    Ok(TenantLocaleSnapshot {
        default_locale: policy.default_locale.into_inner(),
        locales: policy
            .locales
            .into_iter()
            .map(|locale| TenantLocaleRecord {
                locale: locale.locale.as_str().to_string(),
                is_enabled: locale.is_enabled,
                is_default: locale.is_default,
                fallback_locale: locale
                    .fallback_locale
                    .map(|fallback| fallback.as_str().to_string()),
            })
            .collect(),
    })
}

fn constrain_locale_to_tenant(
    requested_locale: Option<&str>,
    locales: &[TenantLocaleRecord],
    tenant_default_locale: &str,
) -> String {
    let locale_map = locales
        .iter()
        .map(|record| (record.locale.as_str(), record))
        .collect::<HashMap<_, _>>();

    if let Some(requested_locale) = requested_locale {
        if locale_map
            .get(requested_locale)
            .is_some_and(|record| record.is_enabled)
        {
            return requested_locale.to_string();
        }

        if let Some(fallback) = locale_map
            .get(requested_locale)
            .and_then(|record| record.fallback_locale.as_deref())
            .and_then(|fallback_locale| locale_map.get(fallback_locale))
            .filter(|record| record.is_enabled)
            .map(|record| record.locale.clone())
        {
            return fallback;
        }

        if let Some(primary) = rustok_api::locale_primary_language(requested_locale)
            && locale_map
                .get(primary.as_str())
                .is_some_and(|record| record.is_enabled)
        {
            return primary;
        }
    }

    if let Some(default_locale) = locales
        .iter()
        .find(|record| record.is_default && record.is_enabled)
        .map(|record| record.locale.clone())
    {
        return default_locale;
    }

    if locale_map
        .get(tenant_default_locale)
        .is_some_and(|record| record.is_enabled)
    {
        return tenant_default_locale.to_string();
    }

    if let Some(primary_default) = rustok_api::locale_primary_language(tenant_default_locale)
        && locale_map
            .get(primary_default.as_str())
            .is_some_and(|record| record.is_enabled)
    {
        return primary_default;
    }

    locales
        .iter()
        .find(|record| record.is_enabled)
        .map(|record| record.locale.clone())
        .unwrap_or_else(|| {
            rustok_api::normalize_locale_tag(tenant_default_locale)
                .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string())
        })
}

/// Invalidate every process-local tenant-locale entry after an unverified or gapped durable
/// tenant-generation recovery. Do not create the cache merely to clear an empty runtime.
pub async fn invalidate_all_tenant_locale_cache(ctx: &ServerRuntimeContext) {
    let Some(cache) = ctx.shared_get::<Arc<TenantLocaleCache>>() else {
        return;
    };
    cache.invalidate_all().await;
}

#[cfg(test)]
mod tests {
    use super::{
        TenantLocaleCache, TenantLocaleCacheKey, TenantLocaleCacheStats, TenantLocaleRecord,
        TenantLocaleSnapshot, constrain_locale_to_tenant, locale_snapshot,
        tenant_locale_entry_weight,
    };
    use rustok_api::request::ResolvedRequestLocale;
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn requested_locale_does_not_replace_the_site_default() {
        let policy = TenantLocaleSnapshot {
            default_locale: "en".into(),
            locales: vec![
                TenantLocaleRecord {
                    locale: "en".into(),
                    is_enabled: true,
                    is_default: true,
                    fallback_locale: None,
                },
                TenantLocaleRecord {
                    locale: "fr".into(),
                    is_enabled: true,
                    is_default: false,
                    fallback_locale: None,
                },
            ],
        };
        let (effective, admission) = locale_snapshot(&policy, Some("fr-CA"));
        assert_eq!(effective, "fr");
        assert_eq!(admission.default_locale(), "en");

        let legacy = TenantLocaleSnapshot {
            default_locale: "en".into(),
            locales: vec![],
        };
        let (effective, admission) = locale_snapshot(&legacy, Some("fr"));
        assert_eq!(effective, "en");
        assert_eq!(admission.default_locale(), "en");
    }

    #[test]
    fn locale_cache_weight_accounts_for_dynamic_strings() {
        let tenant_id = Uuid::new_v4();
        let key = TenantLocaleCacheKey {
            tenant_id,
            version: 1,
        };
        let short = Arc::new(TenantLocaleSnapshot {
            default_locale: "en".into(),
            locales: vec![TenantLocaleRecord {
                locale: "en".to_string(),
                is_enabled: true,
                is_default: true,
                fallback_locale: None,
            }],
        });
        let long = Arc::new(TenantLocaleSnapshot {
            default_locale: "en".into(),
            locales: vec![TenantLocaleRecord {
                locale: "x".repeat(512),
                is_enabled: true,
                is_default: false,
                fallback_locale: Some("y".repeat(512)),
            }],
        });

        assert!(tenant_locale_entry_weight(&key, &long) > tenant_locale_entry_weight(&key, &short));
    }

    #[tokio::test]
    async fn tenant_locale_cache_tracks_hits_misses_and_invalidations() {
        let cache = TenantLocaleCache::new();
        let tenant_id = Uuid::new_v4();

        assert!(cache.get(tenant_id).await.is_none());
        cache.record_db_query();
        let version = cache
            .tenant_version(tenant_id)
            .expect("cache should be enabled");
        cache
            .cache
            .insert(
                cache.cache_key(tenant_id, version),
                Arc::new(TenantLocaleSnapshot {
                    default_locale: "en".into(),
                    locales: vec![TenantLocaleRecord {
                        locale: "en".to_string(),
                        is_enabled: true,
                        is_default: true,
                        fallback_locale: None,
                    }],
                }),
            )
            .await;

        assert!(cache.get(tenant_id).await.is_some());
        cache.invalidate(tenant_id).await;
        assert!(cache.get(tenant_id).await.is_none());

        let stats = cache.stats();
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.misses, 2);
        assert_eq!(stats.db_queries, 1);
        assert_eq!(stats.invalidations, 1);
    }

    #[tokio::test]
    async fn tenant_cache_version_rotates_on_tenant_invalidation() {
        let cache = TenantLocaleCache::with_max_weight(1024 * 1024);
        let tenant_id = Uuid::new_v4();
        let initial = cache
            .tenant_version(tenant_id)
            .expect("cache should be enabled");
        let key = cache.cache_key(tenant_id, initial);

        cache
            .cache
            .insert(
                key.clone(),
                Arc::new(TenantLocaleSnapshot {
                    default_locale: "en".into(),
                    locales: vec![TenantLocaleRecord {
                        locale: "en".to_string(),
                        is_enabled: true,
                        is_default: true,
                        fallback_locale: None,
                    }],
                }),
            )
            .await;
        assert!(cache.get(tenant_id).await.is_some());

        cache.invalidate(tenant_id).await;

        let next = cache
            .tenant_version(tenant_id)
            .expect("cache should remain enabled");
        assert_ne!(initial, next);
        assert!(cache.get(tenant_id).await.is_none());
    }

    #[tokio::test]
    async fn tenant_cache_version_registry_is_bounded_and_fails_closed_on_exhaustion() {
        let cache = TenantLocaleCache::with_limits(1024 * 1024, 2);
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let third = Uuid::new_v4();

        cache.invalidate(first).await;
        cache.invalidate(second).await;
        assert_eq!(cache.tracked_tenant_versions(), 2);

        cache.invalidate(third).await;
        assert!(cache.tracked_tenant_versions() <= 2);
        assert!(cache.tenant_version(third).is_some());
        assert!(cache.tenant_version(first).is_some());

        cache.exhaust_versions();
        cache.invalidate(first).await;
        assert!(cache.tenant_version(first).is_none());
        assert_eq!(cache.tracked_tenant_versions(), 0);
    }

    #[tokio::test]
    async fn tenant_locale_cache_retries_a_load_invalidated_before_completion() {
        let cache = TenantLocaleCache::new();
        let tenant_id = Uuid::new_v4();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let policy = cache
            .get_or_load_with(tenant_id, || true, || async {
                let call = calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let default_locale = if call == 0 {
                    cache.invalidate_all().await;
                    "en"
                } else {
                    "fr"
                };
                Ok(TenantLocaleSnapshot {
                    default_locale: default_locale.into(),
                    locales: vec![],
                })
            })
            .await
            .expect("retry loads the current locale policy");

        assert_eq!(policy.default_locale, "fr");
        assert_eq!(cache.stats().db_queries, 2);
        assert_eq!(
            cache.get(tenant_id).await.expect("current cache hit").default_locale,
            "fr"
        );
    }

    #[tokio::test]
    async fn tenant_locale_cache_rejects_continuous_generation_churn() {
        let cache = TenantLocaleCache::new();
        let tenant_id = Uuid::new_v4();
        let result = cache
            .get_or_load_with(tenant_id, || true, || async {
                cache.invalidate_all().await;
                Ok(TenantLocaleSnapshot {
                    default_locale: "en".into(),
                    locales: vec![],
                })
            })
            .await;

        assert!(result.is_err());
        assert_eq!(
            cache.stats().db_queries,
            super::TENANT_LOCALE_CACHE_READ_ATTEMPTS as u64
        );
    }

    #[tokio::test]
    async fn tenant_locale_cache_bypasses_existing_entries_when_listener_is_unready() {
        let cache = TenantLocaleCache::new();
        let tenant_id = Uuid::new_v4();
        let cached = cache
            .get_or_load_with(tenant_id, || true, || async {
                Ok(TenantLocaleSnapshot {
                    default_locale: "en".into(),
                    locales: vec![],
                })
            })
            .await
            .unwrap();
        assert_eq!(cached.default_locale, "en");

        for expected in ["fr", "de"] {
            let policy = cache
                .get_or_load_with(tenant_id, || false, || async {
                    Ok(TenantLocaleSnapshot {
                        default_locale: expected.into(),
                        locales: vec![],
                    })
                })
                .await
                .unwrap();
            assert_eq!(policy.default_locale, expected);
        }
        assert_eq!(cache.stats().db_queries, 3);
        assert_eq!(cache.get(tenant_id).await.unwrap().default_locale, "en");
    }

    #[tokio::test]
    async fn tenant_locale_cache_retries_when_listener_fails_during_fill() {
        let cache = TenantLocaleCache::new();
        let tenant_id = Uuid::new_v4();
        let ready = std::sync::atomic::AtomicBool::new(true);
        let policy = cache
            .get_or_load_with(
                tenant_id,
                || ready.load(std::sync::atomic::Ordering::Relaxed),
                || async {
                    let was_ready = ready.swap(false, std::sync::atomic::Ordering::Relaxed);
                    Ok(TenantLocaleSnapshot {
                        default_locale: if was_ready { "en" } else { "fr" }.into(),
                        locales: vec![],
                    })
                },
            )
            .await
            .unwrap();

        assert_eq!(policy.default_locale, "fr");
        assert_eq!(cache.stats().db_queries, 2);
    }

    #[test]
    fn empty_tenant_locale_policy_never_accepts_requested_locale() {
        let resolved = ResolvedRequestLocale {
            requested_locale: Some("ru".to_string()),
            effective_locale: "ru".to_string(),
        };

        assert_eq!(
            constrain_locale_to_tenant(resolved.requested_locale.as_deref(), &[], "en"),
            "en"
        );
    }

    #[test]
    fn prefers_requested_enabled_locale() {
        let resolved = ResolvedRequestLocale {
            requested_locale: Some("ru".to_string()),
            effective_locale: "ru".to_string(),
        };
        let locales = vec![
            TenantLocaleRecord {
                locale: "en".to_string(),
                is_enabled: true,
                is_default: true,
                fallback_locale: None,
            },
            TenantLocaleRecord {
                locale: "ru".to_string(),
                is_enabled: true,
                is_default: false,
                fallback_locale: Some("en".to_string()),
            },
        ];

        assert_eq!(
            constrain_locale_to_tenant(resolved.requested_locale.as_deref(), &locales, "en"),
            "ru"
        );
    }

    #[test]
    fn falls_back_from_disabled_requested_locale() {
        let resolved = ResolvedRequestLocale {
            requested_locale: Some("de".to_string()),
            effective_locale: "de".to_string(),
        };
        let locales = vec![
            TenantLocaleRecord {
                locale: "en".to_string(),
                is_enabled: true,
                is_default: true,
                fallback_locale: None,
            },
            TenantLocaleRecord {
                locale: "de".to_string(),
                is_enabled: false,
                is_default: false,
                fallback_locale: Some("en".to_string()),
            },
        ];

        assert_eq!(
            constrain_locale_to_tenant(resolved.requested_locale.as_deref(), &locales, "en"),
            "en"
        );
    }

    #[test]
    fn falls_back_to_primary_language_when_regional_variant_not_explicitly_configured() {
        let resolved = ResolvedRequestLocale {
            requested_locale: Some("en-US".to_string()),
            effective_locale: "en-US".to_string(),
        };
        let locales = vec![TenantLocaleRecord {
            locale: "en".to_string(),
            is_enabled: true,
            is_default: false,
            fallback_locale: None,
        }];

        assert_eq!(
            constrain_locale_to_tenant(resolved.requested_locale.as_deref(), &locales, "ru"),
            "en"
        );
    }

    #[test]
    fn falls_back_to_primary_language_for_tenant_default_locale() {
        let resolved = ResolvedRequestLocale {
            requested_locale: Some("fr".to_string()),
            effective_locale: "fr".to_string(),
        };
        let locales = vec![TenantLocaleRecord {
            locale: "en".to_string(),
            is_enabled: true,
            is_default: false,
            fallback_locale: None,
        }];

        assert_eq!(
            constrain_locale_to_tenant(resolved.requested_locale.as_deref(), &locales, "en-US"),
            "en"
        );
    }

    #[test]
    fn falls_back_to_configured_fallback_locale_when_requested_is_disabled() {
        let resolved = ResolvedRequestLocale {
            requested_locale: Some("fr".to_string()),
            effective_locale: "fr".to_string(),
        };
        let locales = vec![
            TenantLocaleRecord {
                locale: "en".to_string(),
                is_enabled: true,
                is_default: true,
                fallback_locale: None,
            },
            TenantLocaleRecord {
                locale: "es".to_string(),
                is_enabled: true,
                is_default: false,
                fallback_locale: None,
            },
            TenantLocaleRecord {
                locale: "fr".to_string(),
                is_enabled: false,
                is_default: false,
                fallback_locale: Some("es".to_string()),
            },
        ];

        assert_eq!(
            constrain_locale_to_tenant(resolved.requested_locale.as_deref(), &locales, "en"),
            "es"
        );
    }

    #[test]
    fn falls_back_to_first_enabled_when_all_defaults_and_requested_are_disabled() {
        let resolved = ResolvedRequestLocale {
            requested_locale: Some("zh".to_string()),
            effective_locale: "zh".to_string(),
        };
        let locales = vec![
            TenantLocaleRecord {
                locale: "fr".to_string(),
                is_enabled: false,
                is_default: true,
                fallback_locale: None,
            },
            TenantLocaleRecord {
                locale: "es".to_string(),
                is_enabled: true,
                is_default: false,
                fallback_locale: None,
            },
        ];

        assert_eq!(
            constrain_locale_to_tenant(resolved.requested_locale.as_deref(), &locales, "de"),
            "es"
        );
    }

    #[test]
    fn falls_back_to_tenant_default_when_no_locales_enabled() {
        let resolved = ResolvedRequestLocale {
            requested_locale: Some("zh".to_string()),
            effective_locale: "zh".to_string(),
        };
        let locales = vec![TenantLocaleRecord {
            locale: "fr".to_string(),
            is_enabled: false,
            is_default: true,
            fallback_locale: None,
        }];

        assert_eq!(
            constrain_locale_to_tenant(resolved.requested_locale.as_deref(), &locales, "it"),
            "it"
        );
    }

    #[test]
    fn tenant_locale_cache_stats_default_is_zero() {
        let stats = TenantLocaleCacheStats::default();
        assert_eq!(stats.hits, 0);
        assert_eq!(stats.misses, 0);
        assert_eq!(stats.db_queries, 0);
        assert_eq!(stats.invalidations, 0);
        assert_eq!(stats.entries, 0);
    }
}
