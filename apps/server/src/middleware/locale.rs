use std::{
    collections::HashMap,
    sync::{
        Arc,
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
use rustok_api::{
    PLATFORM_FALLBACK_LOCALE, PortActor, PortContext, locale::RuntimeLocalePreferences,
    request::resolve_request_locale_with_preferences,
};
use rustok_cache::LocalCache;
use rustok_core::i18n::Locale;
use rustok_tenant_ports::{TenantLocalePolicyPort, TenantLocalePolicyProjection};
use rustok_web::HttpError;
use uuid::Uuid;

use crate::context::TenantContextExt;
use crate::services::server_runtime_context::ServerRuntimeContext;
use crate::services::tenant_locale_generation::TenantLocaleGenerationListenerHandle;
use rustok_cache::TenantCacheVersions;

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
    publication: Option<Arc<SiteLanguageMetadata>>,
}

/// The language list and ordering come from the final request admission.
/// These labels and the optional site-wide URL preference expire with the
/// same Tenant snapshot, including after a module-settings TenantUpdated.
#[derive(Debug)]
pub(crate) struct SiteLanguageMetadata {
    pub(crate) tenant_id: Uuid,
    pub(crate) labels: HashMap<String, (String, String)>,
    pub(crate) hide_locale_prefix: tokio::sync::OnceCell<bool>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TenantLocaleCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub db_queries: u64,
    pub invalidations: u64,
    pub entries: u64,
}

#[derive(Debug, Clone, Eq, Hash, PartialEq)]
struct TenantLocaleCacheKey {
    tenant_id: Uuid,
    version: u64,
}

#[derive(Clone)]
struct TenantLocaleCache {
    cache: LocalCache<TenantLocaleCacheKey, Arc<TenantLocaleSnapshot>>,
    versions: TenantCacheVersions,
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
            cache: LocalCache::weighted(
                TENANT_LOCALE_CACHE_TTL,
                max_weight_bytes,
                tenant_locale_entry_weight,
            ),
            hits: Arc::new(AtomicU64::new(0)),
            misses: Arc::new(AtomicU64::new(0)),
            db_queries: Arc::new(AtomicU64::new(0)),
            versions: TenantCacheVersions::new(max_tenant_versions),
            invalidations: Arc::new(AtomicU64::new(0)),
        }
    }

    fn tenant_version(&self, tenant_id: Uuid) -> Option<u64> {
        self.versions.token(tenant_id)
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

        let invalidation = self.versions.invalidate(tenant_id);

        if invalidation.clear_all {
            self.cache.invalidate_all().await;
            return;
        }

        if let Some(old_version) = invalidation.old_version {
            self.cache
                .invalidate(&self.cache_key(tenant_id, old_version))
                .await;
        }
    }

    async fn invalidate_all(&self) {
        self.invalidations.fetch_add(1, Ordering::Relaxed);
        self.versions.invalidate_all();
        self.cache.invalidate_all().await;
    }

    #[cfg(test)]
    fn tracked_tenant_versions(&self) -> usize {
        self.versions.tracked_tenants()
    }

    #[cfg(test)]
    fn exhaust_versions(&self) {
        self.versions.exhaust_versions();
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
    if let Some(metadata) = &policy.publication {
        weight = weight
            .saturating_add(std::mem::size_of::<SiteLanguageMetadata>())
            .saturating_add(
                metadata
                    .labels
                    .capacity()
                    .saturating_mul(std::mem::size_of::<(String, (String, String))>()),
            );
        for (tag, (name, native)) in &metadata.labels {
            weight = weight
                .saturating_add(tag.len())
                .saturating_add(name.len())
                .saturating_add(native.len());
        }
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
    let tenant_context = parts.extensions.tenant_context();
    let (mut resolved, preferences) = resolve_request_locale_with_preferences(
        &parts,
        tenant_context.map(|tenant| tenant.default_locale.as_str()),
    );

    tracing::debug!(
        path_group = super::http_stack::trace_path_family(parts.uri.path()),
        "locale::resolve_locale entry"
    );
    if let Some(tenant) = tenant_context {
        let policy = match get_tenant_locales_cached(&ctx, tenant.id).await {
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
        let (effective, admission) = locale_snapshot(&policy, &preferences);
        resolved.effective_locale = effective;
        if let Some(metadata) = &policy.publication
            && parts.uri.path() == crate::controllers::graphql::GRAPHQL_HTTP_PATH
        {
            parts.extensions.insert(metadata.clone());
        }
        parts.extensions.insert(DeliveryLocaleInput {
            tenant_policy: policy,
            preferences,
        });
        parts.extensions.insert(admission);
    }

    let locale = Locale::parse(&resolved.effective_locale).unwrap_or_default();
    parts.extensions.insert(resolved.clone());
    parts.extensions.insert(locale);

    tracing::debug!(path_group = super::http_stack::trace_path_family(parts.uri.path()), effective_locale = %resolved.effective_locale, "locale::resolve_locale calling next");
    let request = Request::from_parts(parts, body);
    let mut response = next.run(request).await;
    let language = response
        .extensions_mut()
        .remove::<DeliveryContentLanguage>()
        .map(|value| value.0)
        .or_else(|| HeaderValue::from_str(&resolved.effective_locale).ok());
    if let Some(value) = language {
        response.headers_mut().insert(CONTENT_LANGUAGE, value);
    }
    Ok(response)
}

/// HTTP requests use one cached policy snapshot for the negotiated language
/// and site default. Deferred transports bind a fresh owner policy below.
pub(crate) async fn resolve_tenant_locale_snapshot(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    requested: &RuntimeLocalePreferences,
) -> Result<(String, rustok_api::SiteLocaleAdmission), sea_orm::DbErr> {
    let policy = get_tenant_locales_cached(ctx, tenant_id).await?;
    Ok(locale_snapshot(&policy, requested))
}

#[derive(Clone)]
pub(crate) struct DeliveryContentLanguage(pub HeaderValue);

/// The same immutable Tenant snapshot used to resolve Channel predicates.
#[derive(Clone)]
pub(crate) struct DeliveryLocaleInput {
    tenant_policy: Arc<TenantLocaleSnapshot>,
    preferences: RuntimeLocalePreferences,
}
pub(crate) async fn read_channel_locale_configuration(
    ctx: &ServerRuntimeContext,
    channel: &rustok_api::ChannelContext,
) -> Result<rustok_channel_ports::ChannelLocaleConfiguration, sea_orm::DbErr> {
    channel_locale_configuration(ctx, channel, ChannelLocaleRead::Authoritative).await
}

enum ChannelLocaleRead {
    AdmittedHttp,
    Authoritative,
}

async fn channel_locale_configuration(
    ctx: &ServerRuntimeContext,
    channel: &rustok_api::ChannelContext,
    source: ChannelLocaleRead,
) -> Result<rustok_channel_ports::ChannelLocaleConfiguration, sea_orm::DbErr> {
    use rustok_channel_ports::{CHANNEL_LOCALE_POLICY_READ_CLAIM, SharedChannelLocalePolicyPort};
    let port = ctx
        .shared_get::<Option<SharedChannelLocalePolicyPort>>()
        .unwrap_or_else(|| ctx.shared_get::<SharedChannelLocalePolicyPort>());
    #[cfg(test)]
    let port = if port.is_none()
        && ctx
            .shared_get::<Option<SharedChannelLocalePolicyPort>>()
            .is_none()
    {
        Some(ctx.shared_get_or_insert_with(|| {
            rustok_channel::locale_policy::in_process_channel_locale_policy_port(
                ctx.db_clone(),
                None,
                Arc::new(rustok_tenant::TenantService::new(ctx.db_clone())),
            )
        }))
    } else {
        port
    };
    let port = port.ok_or_else(|| {
        sea_orm::DbErr::Custom("Selected Channel locale authority unavailable".into())
    })?;
    let context = PortContext::new(
        channel.tenant_id.to_string(),
        PortActor::service("rustok-server.channel-locale"),
        PLATFORM_FALLBACK_LOCALE,
        format!("channel-locale:{}", channel.id),
    )
    .with_claim(CHANNEL_LOCALE_POLICY_READ_CLAIM)
    .with_deadline(TENANT_LOCALE_PORT_TIMEOUT);
    let proof = tokio::time::timeout(
        TENANT_LOCALE_PORT_TIMEOUT,
        match source {
            ChannelLocaleRead::AdmittedHttp => port.read_resolved_locale_policy(context, channel),
            ChannelLocaleRead::Authoritative => port.read_locale_policy(context, channel.id),
        },
    )
    .await
    .map_err(|_| sea_orm::DbErr::Custom("Channel locale policy timed out".into()))?
    .map_err(|err| {
        sea_orm::DbErr::Custom(format!("Channel locale policy failed [{}]", err.code))
    })?;
    proof
        .verify_scope(channel.tenant_id, channel.id, Some(&channel.slug))
        .map_err(|_| sea_orm::DbErr::Custom("Channel locale scope mismatch".into()))?;
    if !channel.is_active || !proof.is_active {
        return Err(sea_orm::DbErr::Custom(
            "Channel language policy is inactive".into(),
        ));
    }
    Ok(proof.configuration)
}

impl DeliveryLocaleInput {
    pub(crate) async fn narrow(
        &self,
        ctx: &ServerRuntimeContext,
        channel: &rustok_api::ChannelContext,
    ) -> Result<Option<(String, rustok_api::SiteLocaleAdmission)>, sea_orm::DbErr> {
        let configuration =
            channel_locale_configuration(ctx, channel, ChannelLocaleRead::AdmittedHttp).await?;
        // Inheritance preserves the admission and language negotiated before
        // Channel resolution. Do not rebuild the locale list or negotiate twice.
        if configuration.policy.is_none() {
            return Ok(None);
        }
        narrow_locale_snapshot(&self.tenant_policy, &self.preferences, &configuration).map(Some)
    }
}

fn narrow_locale_snapshot(
    policy: &TenantLocaleSnapshot,
    preferences: &RuntimeLocalePreferences,
    configuration: &rustok_channel_ports::ChannelLocaleConfiguration,
) -> Result<(String, rustok_api::SiteLocaleAdmission), sea_orm::DbErr> {
    use rustok_api::TenantLocale;
    if configuration.policy.is_none() {
        return Ok(locale_snapshot(policy, preferences));
    }
    let default = TenantLocale::new(&policy.default_locale)
        .map_err(|_| sea_orm::DbErr::Custom("Invalid Tenant default".into()))?;
    let mut enabled = policy
        .locales
        .iter()
        .filter(|row| row.is_enabled)
        .map(|row| TenantLocale::new(&row.locale))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| sea_orm::DbErr::Custom("Invalid Tenant locales".into()))?;
    if policy.locales.is_empty() {
        enabled.push(default.clone());
    }
    let effective = configuration.effective(&enabled, &default).map_err(|err| {
        sea_orm::DbErr::Custom(format!(
            "Channel publication language unavailable [{}]",
            err.code
        ))
    })?;
    let default_locale = effective.default_locale.into_inner();
    let locales = effective
        .locales
        .iter()
        .map(|locale| {
            let name = locale.as_str().to_owned();
            let fallback_locale = policy
                .locales
                .iter()
                .find(|entry| entry.locale == name)
                .and_then(|entry| entry.fallback_locale.clone())
                .filter(|fallback| {
                    effective
                        .locales
                        .iter()
                        .any(|locale| locale.as_str() == fallback)
                });
            TenantLocaleRecord {
                is_default: name == default_locale,
                is_enabled: true,
                locale: name,
                fallback_locale,
            }
        })
        .collect();
    Ok(locale_snapshot(
        &TenantLocaleSnapshot {
            publication: None,
            default_locale,
            locales,
        },
        preferences,
    ))
}

fn locale_snapshot(
    policy: &TenantLocaleSnapshot,
    requested: &RuntimeLocalePreferences,
) -> (String, rustok_api::SiteLocaleAdmission) {
    let locales = &policy.locales;
    let tenant_default = policy.default_locale.as_str();
    // The default is independent of the requested language, including older
    // sites without explicit locale policy rows.
    let site_default = policy.default_locale.clone();
    let effective = constrain_locale_to_tenant(requested, locales, tenant_default);
    let enabled: Vec<&str> = if locales.is_empty() {
        vec![tenant_default]
    } else {
        locales
            .iter()
            .filter(|row| row.is_enabled)
            .map(|row| row.locale.as_str())
            .collect()
    };
    let admission = rustok_api::SiteLocaleAdmission::new(enabled, site_default);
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

pub(crate) async fn read_tenant_locale_policy(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
) -> Result<TenantLocalePolicyProjection, sea_orm::DbErr> {
    let provider = ctx
        .shared_get::<Option<Arc<dyn TenantLocalePolicyPort>>>()
        .unwrap_or_else(|| ctx.shared_get::<Arc<dyn TenantLocalePolicyPort>>());
    #[cfg(test)]
    let provider = if provider.is_none()
        && !ctx
            .shared_get::<Option<Arc<dyn TenantLocalePolicyPort>>>()
            .is_some()
    {
        // Explicit detached unit-test fixture; serving startup binds the selected authority.
        Some(ctx.shared_get_or_insert_with(|| {
            Arc::new(rustok_tenant::TenantService::new(ctx.db_clone()))
                as Arc<dyn TenantLocalePolicyPort>
        }))
    } else {
        provider
    };
    let provider = provider.ok_or_else(|| {
        sea_orm::DbErr::Custom("Selected Tenant locale authority unavailable".into())
    })?;
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("rustok-server.locale-resolver"),
        PLATFORM_FALLBACK_LOCALE,
        format!("tenant-locale-policy:{tenant_id}"),
    )
    .with_deadline(TENANT_LOCALE_PORT_TIMEOUT);
    let projection = tokio::time::timeout(
        TENANT_LOCALE_PORT_TIMEOUT,
        provider.read_locale_policy(context),
    )
    .await
    .map_err(|_| sea_orm::DbErr::Custom("tenant locale policy read timed out".into()))?
    .map_err(|error| {
        sea_orm::DbErr::Custom(format!(
            "tenant locale policy port failed [{}]: {}",
            error.code, error.message
        ))
    })?;
    if projection.tenant_id != tenant_id || projection.revision < 0 {
        return Err(sea_orm::DbErr::Custom(
            "Selected Tenant locale proof mismatch".into(),
        ));
    }
    Ok(projection)
}

async fn load_tenant_locales(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
) -> Result<TenantLocaleSnapshot, sea_orm::DbErr> {
    let mut policy = read_tenant_locale_policy(ctx, tenant_id).await?;
    let publication = (ctx.settings().tenant.profile
        == crate::common::settings::TenantRuntimeProfile::SingleTenant)
        .then(|| {
            Arc::new(SiteLanguageMetadata {
                tenant_id,
                labels: policy
                    .locales
                    .iter_mut()
                    .filter(|entry| entry.is_enabled)
                    .map(|entry| {
                        (
                            entry.locale.as_str().to_owned(),
                            (
                                std::mem::take(&mut entry.name),
                                std::mem::take(&mut entry.native_name),
                            ),
                        )
                    })
                    .collect(),
                hide_locale_prefix: tokio::sync::OnceCell::new(),
            })
        });
    let mut snapshot = snapshot_from_owner(policy);
    snapshot.publication = publication;
    Ok(snapshot)
}

fn snapshot_from_owner(policy: TenantLocalePolicyProjection) -> TenantLocaleSnapshot {
    TenantLocaleSnapshot {
        publication: None,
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
    }
}

/// A deferred transport must bind the owner policy and the local invalidation
/// fence to the same read. Unlike HTTP, it retains the admission across calls.
pub(crate) struct WsLocalePolicyLease {
    policy: TenantLocalePolicyProjection,
    local_version: u64,
}

impl WsLocalePolicyLease {
    pub(crate) async fn narrow(
        &self,
        ctx: &ServerRuntimeContext,
        channel: &rustok_api::ChannelContext,
        requested: Option<&str>,
    ) -> Result<(String, rustok_api::SiteLocaleAdmission), sea_orm::DbErr> {
        let configuration = read_channel_locale_configuration(ctx, channel).await?;
        narrow_locale_snapshot(
            &snapshot_from_owner(self.policy.clone()),
            &RuntimeLocalePreferences::explicit(requested),
            &configuration,
        )
    }
    pub(crate) fn is_current_locally(&self, ctx: &ServerRuntimeContext) -> bool {
        ctx.shared_get::<Arc<TenantLocaleCache>>()
            .is_some_and(|cache| {
                cache.tenant_version(self.policy.tenant_id) == Some(self.local_version)
            })
    }

    pub(crate) async fn revalidate(
        &self,
        ctx: &ServerRuntimeContext,
        remaining: Duration,
    ) -> Result<(), ()> {
        let budget = remaining.min(TENANT_LOCALE_PORT_TIMEOUT);
        if budget.is_zero() || !self.is_current_locally(ctx) {
            return Err(());
        }
        // The owner revision and the complete projection are checked together.
        // Redis/event delivery and cache TTL are not durable policy authority.
        let observed = tokio::time::timeout(
            budget,
            read_tenant_locale_policy(ctx, self.policy.tenant_id),
        )
        .await
        .map_err(|_| ())?
        .map_err(|_| ())?;
        if observed != self.policy || !self.is_current_locally(ctx) {
            return Err(());
        }
        Ok(())
    }
}

pub(crate) async fn resolve_ws_locale_policy(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    preferences: &RuntimeLocalePreferences,
) -> Result<(String, rustok_api::SiteLocaleAdmission, WsLocalePolicyLease), sea_orm::DbErr> {
    let cache = tenant_locale_cache(ctx);
    for _ in 0..TENANT_LOCALE_CACHE_READ_ATTEMPTS {
        let Some(local_version) = cache.tenant_version(tenant_id) else {
            break;
        };
        let policy = read_tenant_locale_policy(ctx, tenant_id).await?;
        if cache.tenant_version(tenant_id) != Some(local_version) {
            continue;
        }
        let (effective, admission) =
            locale_snapshot(&snapshot_from_owner(policy.clone()), preferences);
        let lease = WsLocalePolicyLease {
            policy,
            local_version,
        };
        if lease.is_current_locally(ctx) {
            return Ok((effective, admission, lease));
        }
    }
    Err(sea_orm::DbErr::Custom(
        "tenant locale policy changed during deferred admission".into(),
    ))
}

fn constrain_locale_to_tenant(
    preferences: &RuntimeLocalePreferences,
    locales: &[TenantLocaleRecord],
    tenant_default_locale: &str,
) -> String {
    let locale_map = locales
        .iter()
        .map(|record| (record.locale.as_str(), record))
        .collect::<HashMap<_, _>>();

    // Try positive ranges against one cached snapshot. A wildcard is a
    // ranked range, not a literal locale or permission to override q=0.
    let permitted = |locale: &str| preferences.allows(locale);
    for requested in preferences.ranked() {
        let Some(requested_locale) = requested else {
            if let Some(record) = locales
                .iter()
                .filter(|record| record.is_enabled && preferences.matches_wildcard(&record.locale))
                .min_by_key(|record| (!record.is_default, record.locale.as_str()))
            {
                return record.locale.clone();
            }
            if locales.is_empty() && preferences.matches_wildcard(tenant_default_locale) {
                return tenant_default_locale.to_owned();
            }
            continue;
        };
        if permitted(requested_locale)
            && locale_map
                .get(requested_locale)
                .is_some_and(|record| record.is_enabled)
        {
            return requested_locale.to_string();
        }

        if let Some(fallback) = locale_map
            .get(requested_locale)
            .and_then(|record| record.fallback_locale.as_deref())
            .and_then(|fallback_locale| locale_map.get(fallback_locale))
            .filter(|record| record.is_enabled && permitted(&record.locale))
            .map(|record| record.locale.clone())
        {
            return fallback;
        }

        for candidate in rustok_api::build_locale_candidates([Some(requested_locale)], true) {
            if permitted(&candidate)
                && locale_map
                    .get(candidate.as_str())
                    .is_some_and(|record| record.is_enabled)
            {
                return candidate;
            }
        }
    }

    if let Some(default_locale) = locales
        .iter()
        .find(|record| record.is_default && record.is_enabled && permitted(&record.locale))
        .map(|record| record.locale.clone())
    {
        return default_locale;
    }

    if permitted(tenant_default_locale)
        && locale_map
            .get(tenant_default_locale)
            .is_some_and(|record| record.is_enabled)
    {
        return tenant_default_locale.to_string();
    }

    for candidate in rustok_api::build_locale_candidates([Some(tenant_default_locale)], true) {
        if permitted(&candidate)
            && locale_map
                .get(candidate.as_str())
                .is_some_and(|record| record.is_enabled)
        {
            return candidate;
        }
    }

    if let Some(record) = locales
        .iter()
        .filter(|record| record.is_enabled && permitted(&record.locale))
        .min_by_key(|record| record.locale.as_str())
    {
        return record.locale.clone();
    }

    // Language negotiation is advisory: when every installed language is
    // excluded, serve the site default rather than making the site unusable.
    // Do not fabricate another language or change the admission snapshot.
    rustok_api::RuntimeLocale::new(tenant_default_locale)
        .map(rustok_api::RuntimeLocale::into_inner)
        .unwrap_or_else(|_| PLATFORM_FALLBACK_LOCALE.to_owned())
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
    use rustok_api::{locale::RuntimeLocalePreferences, request::ResolvedRequestLocale};
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn requested_locale_does_not_replace_the_site_default() {
        let policy = TenantLocaleSnapshot {
            publication: None,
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
        let (effective, admission) =
            locale_snapshot(&policy, &RuntimeLocalePreferences::explicit(Some("fr-CA")));
        assert_eq!(effective, "fr");
        assert_eq!(admission.default_locale(), "en");

        let legacy = TenantLocaleSnapshot {
            publication: None,
            default_locale: "en".into(),
            locales: vec![],
        };
        let (effective, admission) =
            locale_snapshot(&legacy, &RuntimeLocalePreferences::explicit(Some("fr")));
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
            publication: None,
            default_locale: "en".into(),
            locales: vec![TenantLocaleRecord {
                locale: "en".to_string(),
                is_enabled: true,
                is_default: true,
                fallback_locale: None,
            }],
        });
        let long = Arc::new(TenantLocaleSnapshot {
            publication: None,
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
                    publication: None,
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
                    publication: None,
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
            .get_or_load_with(
                tenant_id,
                || true,
                || async {
                    let call = calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let default_locale = if call == 0 {
                        cache.invalidate_all().await;
                        "en"
                    } else {
                        "fr"
                    };
                    Ok(TenantLocaleSnapshot {
                        publication: None,
                        default_locale: default_locale.into(),
                        locales: vec![],
                    })
                },
            )
            .await
            .expect("retry loads the current locale policy");

        assert_eq!(policy.default_locale, "fr");
        assert_eq!(cache.stats().db_queries, 2);
        assert_eq!(
            cache
                .get(tenant_id)
                .await
                .expect("current cache hit")
                .default_locale,
            "fr"
        );
    }

    #[tokio::test]
    async fn tenant_locale_cache_rejects_continuous_generation_churn() {
        let cache = TenantLocaleCache::new();
        let tenant_id = Uuid::new_v4();
        let result = cache
            .get_or_load_with(
                tenant_id,
                || true,
                || async {
                    cache.invalidate_all().await;
                    Ok(TenantLocaleSnapshot {
                        publication: None,
                        default_locale: "en".into(),
                        locales: vec![],
                    })
                },
            )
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
            .get_or_load_with(
                tenant_id,
                || true,
                || async {
                    Ok(TenantLocaleSnapshot {
                        publication: None,
                        default_locale: "en".into(),
                        locales: vec![],
                    })
                },
            )
            .await
            .unwrap();
        assert_eq!(cached.default_locale, "en");

        for expected in ["fr", "de"] {
            let policy = cache
                .get_or_load_with(
                    tenant_id,
                    || false,
                    || async {
                        Ok(TenantLocaleSnapshot {
                            publication: None,
                            default_locale: expected.into(),
                            locales: vec![],
                        })
                    },
                )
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
                        publication: None,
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
            constrain_locale_to_tenant(
                &RuntimeLocalePreferences::explicit(resolved.requested_locale.as_deref()),
                &[],
                "en",
            ),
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
            constrain_locale_to_tenant(
                &RuntimeLocalePreferences::explicit(resolved.requested_locale.as_deref()),
                &locales,
                "en",
            ),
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
            constrain_locale_to_tenant(
                &RuntimeLocalePreferences::explicit(resolved.requested_locale.as_deref()),
                &locales,
                "en",
            ),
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
            constrain_locale_to_tenant(
                &RuntimeLocalePreferences::explicit(resolved.requested_locale.as_deref()),
                &locales,
                "ru",
            ),
            "en"
        );
    }

    #[test]
    fn ranked_browser_preferences_are_admitted_before_site_default() {
        let policy = TenantLocaleSnapshot {
            publication: None,
            default_locale: "en".into(),
            locales: ["en", "fr", "zh-Hant"]
                .into_iter()
                .map(|locale| TenantLocaleRecord {
                    locale: locale.into(),
                    is_enabled: true,
                    is_default: locale == "en",
                    fallback_locale: None,
                })
                .chain(std::iter::once(TenantLocaleRecord {
                    locale: "de".into(),
                    is_enabled: false,
                    is_default: false,
                    fallback_locale: None,
                }))
                .collect(),
        };
        assert_eq!(
            locale_snapshot(
                &policy,
                &RuntimeLocalePreferences::from_accept_language("de, fr")
            )
            .0,
            "fr"
        );
        assert_eq!(
            locale_snapshot(
                &policy,
                &RuntimeLocalePreferences::from_accept_language("de, zh-Hant-TW, fr")
            )
            .0,
            "zh-Hant"
        );
        assert_eq!(
            locale_snapshot(
                &policy,
                &RuntimeLocalePreferences::from_accept_language("de, und, ja")
            )
            .0,
            "en"
        );
        assert_eq!(
            locale_snapshot(&policy, &RuntimeLocalePreferences::explicit(Some("de"))).0,
            "en"
        );
    }

    #[test]
    fn tenant_negotiation_respects_exclusions_and_ranked_wildcards() {
        let policy = TenantLocaleSnapshot {
            publication: None,
            default_locale: "en".into(),
            locales: ["en", "fr", "fr-CA", "ru"]
                .into_iter()
                .map(|locale| TenantLocaleRecord {
                    locale: locale.into(),
                    is_enabled: true,
                    is_default: locale == "en",
                    fallback_locale: None,
                })
                .chain(std::iter::once(TenantLocaleRecord {
                    locale: "de".into(),
                    is_enabled: false,
                    is_default: false,
                    fallback_locale: Some("fr".into()),
                }))
                .collect(),
        };
        for (header, expected) in [
            ("de, fr;q=0, ru;q=0.8", "ru"),
            ("fr-FR, fr;q=0, ru;q=0.8", "ru"),
            ("fr;q=0, fr-CA", "fr-CA"),
            ("*;q=1, ru;q=0.5", "en"),
            ("en;q=0, fr;q=0, *", "ru"),
            ("*;q=0, ru;q=0.8", "ru"),
            ("en;q=0, fr;q=0, ru;q=0", "en"),
            ("*;q=0", "en"),
        ] {
            let (effective, admission) = locale_snapshot(
                &policy,
                &RuntimeLocalePreferences::from_accept_language(header),
            );
            assert_eq!(effective, expected, "{header}");
            assert_eq!(admission.default_locale(), "en");
        }
    }

    #[test]
    fn tenant_locale_snapshot_preserves_script_and_regional_parents() {
        for (requested, parent, generic) in
            [("zh-Hant-TW", "zh-Hant", "zh"), ("es-MX", "es-419", "es")]
        {
            let policy = TenantLocaleSnapshot {
                publication: None,
                default_locale: "en".into(),
                locales: ["en", generic, parent]
                    .into_iter()
                    .map(|locale| TenantLocaleRecord {
                        locale: locale.into(),
                        is_enabled: true,
                        is_default: locale == "en",
                        fallback_locale: None,
                    })
                    .collect(),
            };
            let (effective, admission) = locale_snapshot(
                &policy,
                &RuntimeLocalePreferences::explicit(Some(requested)),
            );
            assert_eq!(effective, parent);
            assert_eq!(admission.default_locale(), "en");
            assert_eq!(
                locale_snapshot(&policy, &RuntimeLocalePreferences::explicit(Some("und"))).0,
                "en"
            );
        }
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
            constrain_locale_to_tenant(
                &RuntimeLocalePreferences::explicit(resolved.requested_locale.as_deref()),
                &locales,
                "en-US",
            ),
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
            constrain_locale_to_tenant(
                &RuntimeLocalePreferences::explicit(resolved.requested_locale.as_deref()),
                &locales,
                "en",
            ),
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
            constrain_locale_to_tenant(
                &RuntimeLocalePreferences::explicit(resolved.requested_locale.as_deref()),
                &locales,
                "de",
            ),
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
            constrain_locale_to_tenant(
                &RuntimeLocalePreferences::explicit(resolved.requested_locale.as_deref()),
                &locales,
                "it",
            ),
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

#[cfg(test)]
#[test]
fn explicit_channel_language_scope_narrows_ranked_preferences_and_fallback() {
    use rustok_api::TenantLocale;
    use rustok_channel_ports::{ChannelLocaleConfiguration, ChannelLocalePolicy};
    let tag = |value| TenantLocale::new(value).unwrap();
    let mut policy = TenantLocaleSnapshot {
        publication: None,
        default_locale: "en".into(),
        locales: ["en", "ru", "de", "sr-Latn-RS", "ga-IE"]
            .into_iter()
            .map(|locale| TenantLocaleRecord {
                locale: locale.into(),
                is_enabled: true,
                is_default: locale == "en",
                fallback_locale: Some("en".into()),
            })
            .collect(),
    };
    let configured = ChannelLocaleConfiguration {
        revision: 1,
        policy: Some(ChannelLocalePolicy {
            locales: vec![tag("ru"), tag("sr-Latn-RS")],
            default_locale: tag("ru"),
        }),
    };
    let preferences = RuntimeLocalePreferences::from_accept_language("en;q=1,sr-Latn-RS;q=0.8");
    let (locale, admission) = narrow_locale_snapshot(&policy, &preferences, &configured).unwrap();
    assert_eq!(locale, "sr-Latn-RS");
    assert_eq!(admission.default_locale(), "ru");
    assert_eq!(
        admission.enabled_locales().collect::<Vec<_>>(),
        ["ru", "sr-Latn-RS"]
    );
    assert_eq!(
        narrow_locale_snapshot(
            &policy,
            &RuntimeLocalePreferences::explicit(Some("ga-IE")),
            &configured
        )
        .unwrap()
        .0,
        "ru"
    );
    policy
        .locales
        .iter_mut()
        .find(|row| row.locale == "ru")
        .unwrap()
        .is_enabled = false;
    assert_eq!(
        narrow_locale_snapshot(&policy, &preferences, &configured)
            .unwrap()
            .1
            .default_locale(),
        "sr-Latn-RS"
    );
    policy
        .locales
        .iter_mut()
        .find(|row| row.locale == "sr-Latn-RS")
        .unwrap()
        .is_enabled = false;
    assert!(narrow_locale_snapshot(&policy, &preferences, &configured).is_err());
}
