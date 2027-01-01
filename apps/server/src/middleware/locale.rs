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
use rustok_cache::{CacheLoadSource, CacheService, SnapshotCache};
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
const LOCALE_OWNER_PORT_TIMEOUT: Duration = Duration::from_secs(2);
const TENANT_LOCALE_CACHE_READ_ATTEMPTS: usize = 3;
const TENANT_LOCALE_CACHE_MAX_TENANT_VERSIONS: usize = 16 * 1024;

#[derive(Debug, Clone)]
struct LocaleRecord {
    locale: String,
    is_enabled: bool,
    is_default: bool,
    fallback_locale: Option<String>,
}

#[derive(Debug)]
struct LocaleSnapshot {
    default_locale: String,
    locales: Vec<LocaleRecord>,
    publication: Option<Arc<SiteLanguageMetadata>>,
}

/// Independent-authoring language labels and optional URL preference expire
/// with that scope's Tenant cache snapshot until the remaining cutover.
/// Selected Channel delivery attaches its verified owner projection instead.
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
    cache: SnapshotCache<TenantLocaleCacheKey, Arc<LocaleSnapshot>>,
    versions: TenantCacheVersions,
    hits: Arc<AtomicU64>,
    misses: Arc<AtomicU64>,
    db_queries: Arc<AtomicU64>,
    invalidations: Arc<AtomicU64>,
}

impl TenantLocaleCache {
    fn new(service: &CacheService) -> Self {
        Self::with_limits(
            service,
            TENANT_LOCALE_CACHE_MAX_WEIGHT_BYTES,
            TENANT_LOCALE_CACHE_MAX_TENANT_VERSIONS,
        )
    }

    fn with_limits(
        service: &CacheService,
        max_weight_bytes: u64,
        max_tenant_versions: usize,
    ) -> Self {
        Self {
            cache: service.snapshot_cache(
                TENANT_LOCALE_CACHE_TTL,
                max_weight_bytes,
                tenant_locale_entry_weight,
                |_| None,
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

    async fn get_or_load(
        &self,
        ctx: &ServerRuntimeContext,
        tenant_id: Uuid,
    ) -> Result<Arc<LocaleSnapshot>, sea_orm::DbErr> {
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
    ) -> Result<Arc<LocaleSnapshot>, sea_orm::DbErr>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<LocaleSnapshot, sea_orm::DbErr>>,
    {
        for _ in 0..TENANT_LOCALE_CACHE_READ_ATTEMPTS {
            let before = self.tenant_version(tenant_id);
            let cached_version = before.filter(|_| cache_usable());

            let result = if let Some(version) = cached_version {
                let loaded = self
                    .cache
                    .try_get_with(self.cache_key(tenant_id, version), async {
                        // Never start an owner read under an already invalidated token.
                        if self.tenant_version(tenant_id) != before || !cache_usable() {
                            return Err(sea_orm::DbErr::Custom(
                                "locale cache generation changed".into(),
                            ));
                        }
                        self.record_db_query();
                        load().await.map(Arc::new)
                    })
                    .await;
                if matches!(&loaded, Ok((_, CacheLoadSource::Hit))) {
                    self.hits.fetch_add(1, Ordering::Relaxed);
                } else {
                    self.misses.fetch_add(1, Ordering::Relaxed);
                }
                loaded.map(|(value, _)| value).map_err(|error| {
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

fn tenant_locale_entry_weight(_key: &TenantLocaleCacheKey, policy: &Arc<LocaleSnapshot>) -> u32 {
    let mut weight = std::mem::size_of::<TenantLocaleCacheKey>()
        .saturating_add(std::mem::size_of::<Arc<LocaleSnapshot>>())
        .saturating_add(std::mem::size_of::<LocaleSnapshot>())
        .saturating_add(policy.default_locale.len());
    for locale in &policy.locales {
        weight = weight
            .saturating_add(std::mem::size_of::<LocaleRecord>())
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
        return existing;
    }
    let service = crate::services::cache_runtime::ensure_cache_service(ctx);
    ctx.shared_get_or_insert_with(|| Arc::new(TenantLocaleCache::new(&service)))
}

/// Parse presentation preferences before authorization and routing. There is
/// deliberately no language-policy I/O at this stage.
pub async fn prepare_locale(request: Request, next: Next) -> Response {
    let (mut parts, body) = request.into_parts();
    let (resolved, preferences) = resolve_request_locale_with_preferences(&parts, None);
    let provisional = resolved.effective_locale.clone();
    parts.extensions.remove::<SelectedDeliveryChannel>();
    parts.extensions.remove::<rustok_api::SiteLocaleAdmission>();
    parts
        .extensions
        .remove::<rustok_channel_ports::ChannelLocaleProjection>();
    parts.extensions.remove::<Arc<SiteLanguageMetadata>>();
    parts.extensions.insert(DeliveryLocaleInput { preferences });
    parts
        .extensions
        .insert(Locale::parse(&provisional).unwrap_or_default());
    parts.extensions.insert(resolved);
    let mut response = next.run(Request::from_parts(parts, body)).await;
    // Early auth/routing responses have presentation preferences only.
    if !response.headers().contains_key(CONTENT_LANGUAGE)
        && let Ok(value) = HeaderValue::from_str(&provisional)
    {
        response.headers_mut().insert(CONTENT_LANGUAGE, value);
    }
    response
}

/// Set only on the actual host's selected delivery route, not on independent
/// admin/authoring routes which may also have a default Channel identity.
#[derive(Clone, Copy)]
pub(crate) struct SelectedDeliveryChannel(pub Uuid);

/// Resolve the operation's language exactly once, after Channel selection.
/// The same finalizer also serves explicitly channel-independent routes.
pub async fn resolve_locale(
    State(ctx): State<ServerRuntimeContext>,
    request: Request,
    next: Next,
) -> Result<Response, axum::http::StatusCode> {
    let (mut parts, body) = request.into_parts();
    let (mut resolved, preferences) = match parts.extensions.remove::<DeliveryLocaleInput>() {
        Some(input) => (
            parts
                .extensions
                .remove::<rustok_api::request::ResolvedRequestLocale>()
                .ok_or(axum::http::StatusCode::INTERNAL_SERVER_ERROR)?,
            input.preferences,
        ),
        // An explicitly channel-independent router need not install the
        // provisional middleware. The same finalizer parses its preferences.
        None if parts.extensions.get::<SelectedDeliveryChannel>().is_none() => {
            resolve_request_locale_with_preferences(&parts, None)
        }
        None => return Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR),
    };
    let tenant_id = parts.extensions.tenant_context().map(|tenant| tenant.id);
    parts.extensions.remove::<rustok_api::SiteLocaleAdmission>();
    parts
        .extensions
        .remove::<rustok_channel_ports::ChannelLocaleProjection>();
    parts.extensions.remove::<Arc<SiteLanguageMetadata>>();
    if let Some(SelectedDeliveryChannel(id)) = parts.extensions.remove::<SelectedDeliveryChannel>()
    {
        let channel = parts
            .extensions
            .get::<crate::context::ChannelContextExtension>()
            .map(|value| &value.0)
            .filter(|channel| channel.id == id && Some(channel.tenant_id) == tenant_id)
            .ok_or(axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
        let (effective, admission, proof) = resolve_selected_channel_locale(
            &ctx,
            channel,
            &preferences,
            ChannelLocaleRead::AdmittedHttp,
        )
        .await
        .map_err(|_| axum::http::StatusCode::SERVICE_UNAVAILABLE)?;
        resolved.effective_locale = effective;
        let fallback = admission.default_locale().to_owned();
        parts.extensions.insert(admission);
        parts.extensions.insert(proof);
        // Transitional request presentation carrier; never changes project
        // binding or Tenant's stored configuration.
        let presentation = parts
            .extensions
            .get_mut::<crate::context::TenantContextExtension>()
            .ok_or(axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
        presentation.0.default_locale = fallback;
    } else if let Some(tenant_id) = tenant_id {
        // Explicitly independent authoring path, pending its separate locale
        // ownership cutover. Never entered on a failed selected Channel read.
        let policy = match get_tenant_locales_cached(&ctx, tenant_id).await {
            Ok(snapshot) => snapshot,
            Err(_error) => {
                tracing::error!(%tenant_id, error_code = "tenant_locale_cache_lookup_failed", "Independent authoring language lookup failed");
                return Ok(
                    HttpError::internal("Failed to resolve authoring locale policy")
                        .into_response(),
                );
            }
        };
        let (effective, admission) = locale_snapshot(&policy, &preferences);
        resolved.effective_locale = effective;
        if let Some(metadata) = &policy.publication
            && parts.uri.path() == crate::controllers::graphql::GRAPHQL_HTTP_PATH
            && parts
                .extensions
                .get::<crate::context::ChannelContextExtension>()
                .is_none()
        {
            parts.extensions.insert(metadata.clone());
        }
        let fallback = admission.default_locale().to_owned();
        parts.extensions.insert(admission);
        if let Some(presentation) = parts
            .extensions
            .get_mut::<crate::context::TenantContextExtension>()
        {
            presentation.0.default_locale = fallback;
        }
    }

    let effective = resolved.effective_locale.clone();
    parts
        .extensions
        .insert(Locale::parse(&effective).unwrap_or_default());
    parts.extensions.insert(resolved);
    let mut response = next.run(Request::from_parts(parts, body)).await;
    if let Ok(value) = HeaderValue::from_str(&effective) {
        response.headers_mut().insert(CONTENT_LANGUAGE, value);
    }
    Ok(response)
}

/// Request language preferences retained for selected Channel negotiation.
#[derive(Clone)]
pub(crate) struct DeliveryLocaleInput {
    preferences: RuntimeLocalePreferences,
}
pub(crate) async fn read_channel_locale_configuration(
    ctx: &ServerRuntimeContext,
    channel: &rustok_api::ChannelContext,
) -> Result<rustok_channel_ports::ChannelLocaleConfiguration, sea_orm::DbErr> {
    Ok(
        read_channel_locale_projection(ctx, channel, ChannelLocaleRead::Authoritative)
            .await?
            .configuration,
    )
}

enum ChannelLocaleRead {
    AdmittedHttp,
    Authoritative,
}

async fn read_channel_locale_projection(
    ctx: &ServerRuntimeContext,
    channel: &rustok_api::ChannelContext,
    source: ChannelLocaleRead,
) -> Result<rustok_channel_ports::ChannelLocaleProjection, sea_orm::DbErr> {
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
    .with_deadline(LOCALE_OWNER_PORT_TIMEOUT);
    let proof = tokio::time::timeout(
        LOCALE_OWNER_PORT_TIMEOUT,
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
    Ok(proof)
}

impl DeliveryLocaleInput {
    pub(crate) fn routing_preference(&self) -> Option<String> {
        self.preferences.preferred_locale().map(str::to_owned)
    }
}

async fn resolve_selected_channel_locale(
    ctx: &ServerRuntimeContext,
    channel: &rustok_api::ChannelContext,
    preferences: &RuntimeLocalePreferences,
    source: ChannelLocaleRead,
) -> Result<
    (
        String,
        rustok_api::SiteLocaleAdmission,
        rustok_channel_ports::ChannelLocaleProjection,
    ),
    sea_orm::DbErr,
> {
    let proof = read_channel_locale_projection(ctx, channel, source).await?;
    let (locale, admission) = channel_locale_snapshot(preferences, &proof.configuration)?;
    let admission = admission
        .with_channel_policy(
            rustok_api::ChannelPublicationScope {
                tenant_id: proof.tenant_id,
                channel_id: proof.channel_id,
                slug: proof.slug.clone(),
                revision: proof.configuration.revision,
            },
            proof.configuration.policy.fallbacks.clone(),
        )
        .map_err(|err| {
            sea_orm::DbErr::Custom(format!(
                "Channel publication admission unavailable [{}]",
                err.code
            ))
        })?;
    Ok((locale, admission, proof))
}

fn channel_locale_snapshot(
    preferences: &RuntimeLocalePreferences,
    configuration: &rustok_channel_ports::ChannelLocaleConfiguration,
) -> Result<(String, rustok_api::SiteLocaleAdmission), sea_orm::DbErr> {
    configuration.validate().map_err(|err| {
        sea_orm::DbErr::Custom(format!(
            "Channel publication language unavailable [{}]",
            err.code
        ))
    })?;
    let policy = &configuration.policy;
    let default_locale = policy.default_locale.as_str().to_owned();
    let locales = policy
        .locales
        .iter()
        .map(|locale| LocaleRecord {
            is_default: locale == &policy.default_locale,
            is_enabled: true,
            locale: locale.as_str().to_owned(),
            fallback_locale: policy
                .fallbacks
                .get(locale)
                .map(|tag| tag.as_str().to_owned()),
        })
        .collect();
    Ok(locale_snapshot(
        &LocaleSnapshot {
            publication: None,
            default_locale,
            locales,
        },
        preferences,
    ))
}

fn locale_snapshot(
    policy: &LocaleSnapshot,
    requested: &RuntimeLocalePreferences,
) -> (String, rustok_api::SiteLocaleAdmission) {
    let locales = &policy.locales;
    let default_locale = policy.default_locale.as_str();
    // The default is independent of the requested language, including older
    // sites without explicit locale policy rows.
    let site_default = policy.default_locale.clone();
    let effective = negotiate_locale(requested, locales, default_locale);
    let enabled: Vec<&str> = if locales.is_empty() {
        vec![default_locale]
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
) -> Result<Arc<LocaleSnapshot>, sea_orm::DbErr> {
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
    .with_deadline(LOCALE_OWNER_PORT_TIMEOUT);
    let projection = tokio::time::timeout(
        LOCALE_OWNER_PORT_TIMEOUT,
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
) -> Result<LocaleSnapshot, sea_orm::DbErr> {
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

fn snapshot_from_owner(policy: TenantLocalePolicyProjection) -> LocaleSnapshot {
    LocaleSnapshot {
        publication: None,
        default_locale: policy.default_locale.into_inner(),
        locales: policy
            .locales
            .into_iter()
            .map(|locale| LocaleRecord {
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

/// A deferred transport retains the exact selected owner and local fence.
pub(crate) enum WsLocalePolicyLease {
    Independent {
        policy: TenantLocalePolicyProjection,
        local_version: u64,
    },
    Channel {
        context: Box<rustok_api::ChannelContext>,
        policy: rustok_channel_ports::ChannelLocaleProjection,
        local_version: u64,
        cache: crate::middleware::channel::ChannelCacheInvalidator,
    },
}

impl WsLocalePolicyLease {
    pub(crate) fn is_current_locally(&self, ctx: &ServerRuntimeContext) -> bool {
        match self {
            Self::Independent {
                policy,
                local_version,
            } => ctx
                .shared_get::<Arc<TenantLocaleCache>>()
                .is_some_and(|cache| {
                    cache.tenant_version(policy.tenant_id) == Some(*local_version)
                }),
            Self::Channel {
                policy,
                local_version,
                cache,
                ..
            } => cache.tenant_version(policy.tenant_id) == Some(*local_version),
        }
    }

    pub(crate) fn channel_projection(
        &self,
    ) -> Option<&rustok_channel_ports::ChannelLocaleProjection> {
        match self {
            Self::Channel { policy, .. } => Some(policy),
            Self::Independent { .. } => None,
        }
    }

    pub(crate) async fn revalidate(
        &self,
        ctx: &ServerRuntimeContext,
        remaining: Duration,
    ) -> Result<(), ()> {
        let budget = remaining.min(LOCALE_OWNER_PORT_TIMEOUT);
        if budget.is_zero() || !self.is_current_locally(ctx) {
            return Err(());
        }
        // The complete selected owner projection is checked under the
        // credential ceiling, independently of cache notification delivery.
        let unchanged = match self {
            Self::Independent { policy, .. } => {
                let observed =
                    tokio::time::timeout(budget, read_tenant_locale_policy(ctx, policy.tenant_id))
                        .await
                        .map_err(|_| ())?
                        .map_err(|_| ())?;
                observed == *policy
            }
            Self::Channel {
                context, policy, ..
            } => {
                let observed = tokio::time::timeout(
                    budget,
                    read_channel_locale_projection(ctx, context, ChannelLocaleRead::Authoritative),
                )
                .await
                .map_err(|_| ())?
                .map_err(|_| ())?;
                observed == *policy
            }
        };
        if !unchanged || !self.is_current_locally(ctx) {
            return Err(());
        }
        Ok(())
    }
}

pub(crate) async fn resolve_ws_channel_locale_policy(
    ctx: &ServerRuntimeContext,
    channel: &rustok_api::ChannelContext,
    preferences: &RuntimeLocalePreferences,
) -> Result<(String, rustok_api::SiteLocaleAdmission, WsLocalePolicyLease), sea_orm::DbErr> {
    let cache = crate::middleware::channel::channel_cache_invalidator(ctx);
    for _ in 0..TENANT_LOCALE_CACHE_READ_ATTEMPTS {
        let Some(local_version) = cache.tenant_version(channel.tenant_id) else {
            break;
        };
        let (effective, admission, policy) = resolve_selected_channel_locale(
            ctx,
            channel,
            preferences,
            ChannelLocaleRead::Authoritative,
        )
        .await?;
        let lease = WsLocalePolicyLease::Channel {
            context: Box::new(channel.clone()),
            policy,
            local_version,
            cache: cache.clone(),
        };
        if lease.is_current_locally(ctx) {
            return Ok((effective, admission, lease));
        }
    }
    Err(sea_orm::DbErr::Custom(
        "Channel locale policy changed during deferred admission".into(),
    ))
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
        let lease = WsLocalePolicyLease::Independent {
            policy,
            local_version,
        };
        if lease.is_current_locally(ctx) {
            return Ok((effective, admission, lease));
        }
    }
    Err(sea_orm::DbErr::Custom(
        "Independent authoring locale policy changed during deferred admission".into(),
    ))
}

fn negotiate_locale(
    preferences: &RuntimeLocalePreferences,
    locales: &[LocaleRecord],
    default_locale: &str,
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
            if locales.is_empty() && preferences.matches_wildcard(default_locale) {
                return default_locale.to_owned();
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

    if permitted(default_locale)
        && locale_map
            .get(default_locale)
            .is_some_and(|record| record.is_enabled)
    {
        return default_locale.to_string();
    }

    for candidate in rustok_api::build_locale_candidates([Some(default_locale)], true) {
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
    rustok_api::RuntimeLocale::new(default_locale)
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
        LocaleRecord, LocaleSnapshot, TenantLocaleCache, TenantLocaleCacheKey,
        TenantLocaleCacheStats, locale_snapshot, negotiate_locale, tenant_locale_entry_weight,
    };
    use rustok_api::{locale::RuntimeLocalePreferences, request::ResolvedRequestLocale};
    use rustok_cache::CacheService;
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn selected_channel_locale_runtime_avoids_tenant_language_reads_and_binds_ws_lease() {
        use crate::{
            context::{OptionalChannel, TenantContextExtension},
            services::server_runtime_context::ServerRuntimeContext,
        };
        use axum::{
            Extension, Json, Router,
            body::{Body, to_bytes},
            http::{Request, StatusCode},
            middleware as axum_middleware,
            routing::get,
        };
        use rustok_api::{
            PortActor, PortContext, RuntimeLocale, SiteLocaleAdmission, TenantContext,
        };
        use rustok_channel::{ChannelService, CreateChannelInput};
        use rustok_channel_ports::{
            CHANNEL_LOCALE_POLICY_WRITE_CLAIM, ChannelLocalePolicy, ChannelLocaleProjection,
            ReplaceChannelLocalePolicy, SharedChannelLocalePolicyPort,
        };
        use rustok_migrations::SqliteTestMigrator;
        use rustok_tenant_ports::TenantLocalePolicyPort;
        use sea_orm::{ActiveModelTrait, Set};
        use tower::ServiceExt;

        async fn probe(
            OptionalChannel(channel): OptionalChannel,
            Extension(locale): Extension<ResolvedRequestLocale>,
            Extension(admission): Extension<SiteLocaleAdmission>,
            Extension(proof): Extension<ChannelLocaleProjection>,
        ) -> Json<serde_json::Value> {
            let scope = admission.channel_scope().expect("selected neutral proof");
            assert_eq!(scope.tenant_id, proof.tenant_id);
            assert_eq!(scope.channel_id, proof.channel_id);
            assert_eq!(scope.slug, proof.slug);
            assert_eq!(scope.revision, proof.configuration.revision);
            assert!(
                admission
                    .exact_candidates(&locale.effective_locale)
                    .iter()
                    .all(|tag| proof
                        .configuration
                        .policy
                        .locales
                        .iter()
                        .any(|enabled| enabled.as_str() == tag))
            );
            Json(serde_json::json!({
                "channel": channel,
                "effective": locale.effective_locale,
                "default": admission.default_locale(),
                "enabled": admission.enabled_locales().collect::<Vec<_>>(),
                "proof": proof,
            }))
        }
        let db = rustok_test_utils::db::setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant_id = Uuid::new_v4();
        let now = chrono::Utc::now();
        let owner_row = crate::models::tenants::ActiveModel {
            id: Set(tenant_id),
            name: Set("Channel locale test".into()),
            slug: Set(format!("channel-locale-{tenant_id}")),
            domain: Set(None),
            settings: Set(serde_json::json!({})),
            default_locale: Set("en".into()),
            is_active: Set(true),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let tenant = TenantContext {
            id: owner_row.id,
            name: owner_row.name,
            slug: owner_row.slug,
            domain: owner_row.domain,
            settings: owner_row.settings,
            default_locale: owner_row.default_locale,
            is_active: owner_row.is_active,
        };
        let owner = ChannelService::new(db.clone());
        let port =
            rustok_channel::locale_policy::in_process_channel_locale_policy_port(db.clone(), None);
        let write = || {
            PortContext::new(
                tenant_id.to_string(),
                PortActor::user(Uuid::new_v4().to_string()),
                "en",
                "test-channel-locale",
            )
            .with_claim(CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
            .with_deadline(std::time::Duration::from_secs(3))
        };
        let tag = |raw| RuntimeLocale::new(raw).unwrap();
        let mut configured = Vec::new();
        for (slug, default, tags) in [
            ("web-fr", "fr-FR", vec!["fr-FR", "fr"]),
            ("mobile-sr", "sr-Latn-RS", vec!["sr-Latn-RS"]),
        ] {
            let channel = owner
                .create_channel(CreateChannelInput {
                    tenant_id,
                    slug: slug.into(),
                    name: slug.into(),
                    settings: None,
                })
                .await
                .unwrap();
            let policy = ChannelLocalePolicy {
                locales: tags.into_iter().map(tag).collect(),
                default_locale: tag(default),
                fallbacks: Default::default(),
            };
            let proof = port
                .replace_publication_locale_policy(
                    write(),
                    channel.id,
                    ReplaceChannelLocalePolicy {
                        expected_revision: 0,
                        policy,
                    },
                )
                .await
                .unwrap();
            configured.push((slug, proof));
        }
        let ctx = ServerRuntimeContext::new(db, Default::default());
        // Any attempted old preliminary Tenant language read would fail.
        ctx.shared_insert::<Option<Arc<dyn TenantLocalePolicyPort>>>(None);
        ctx.shared_insert::<Option<SharedChannelLocalePolicyPort>>(Some(port.clone()));
        let router = Router::new()
            .route("/probe", get(probe))
            .layer(axum_middleware::from_fn_with_state(
                ctx.clone(),
                super::resolve_locale,
            ))
            .layer(axum_middleware::from_fn_with_state(
                ctx.clone(),
                crate::middleware::channel::resolve,
            ))
            .layer(axum_middleware::from_fn(super::prepare_locale));
        let request = |slug: &str, accept: &str| {
            let mut req = Request::builder()
                .uri("/probe")
                .header("x-channel-slug", slug)
                .header("accept-language", accept)
                .body(Body::empty())
                .unwrap();
            req.extensions_mut()
                .insert(TenantContextExtension(tenant.clone()));
            req
        };
        let mut ws_context = None;
        for ((slug, proof), expected, accept) in [
            (&configured[0], "fr", "en;q=1,fr;q=0.8"),
            (&configured[1], "sr-Latn-RS", "en"),
        ] {
            let response = router.clone().oneshot(request(slug, accept)).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.headers().get("content-language").unwrap(),
                expected
            );
            let json: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap())
                    .unwrap();
            assert_eq!(json["effective"], expected);
            assert_eq!(
                json["default"],
                proof.configuration.policy.default_locale.as_str()
            );
            assert_eq!(
                serde_json::from_value::<ChannelLocaleProjection>(json["proof"].clone()).unwrap(),
                *proof
            );
            let channel: rustok_api::ChannelContext =
                serde_json::from_value(json["channel"].clone()).unwrap();
            if ws_context.is_none() {
                ws_context = Some(channel);
            }
        }
        assert_eq!(super::tenant_locale_cache_stats(&ctx).await.db_queries, 0);
        let channel = ws_context.unwrap();
        let (_, admission, lease) = super::resolve_ws_channel_locale_policy(
            &ctx,
            &channel,
            &RuntimeLocalePreferences::explicit(Some("fr")),
        )
        .await
        .unwrap();
        assert_eq!(admission.default_locale(), "fr-FR");
        super::invalidate_tenant_locale_cache(&ctx, tenant_id).await;
        assert!(lease.is_current_locally(&ctx));
        assert!(
            lease
                .revalidate(&ctx, std::time::Duration::from_secs(2))
                .await
                .is_ok()
        );
        port.replace_publication_locale_policy(
            write(),
            channel.id,
            ReplaceChannelLocalePolicy {
                expected_revision: 1,
                policy: ChannelLocalePolicy::single(tag("ja")),
            },
        )
        .await
        .unwrap();
        // No notification: exact authoritative owner comparison still closes the lease.
        assert!(
            lease
                .revalidate(&ctx, std::time::Duration::from_secs(2))
                .await
                .is_err()
        );
        let (_, admission, fresh) = super::resolve_ws_channel_locale_policy(
            &ctx,
            &channel,
            &RuntimeLocalePreferences::explicit(None),
        )
        .await
        .unwrap();
        assert_eq!(admission.default_locale(), "ja");
        crate::middleware::channel::invalidate_tenant_channel_cache_local(&ctx, tenant_id).await;
        assert!(!fresh.is_current_locally(&ctx));
        ctx.shared_insert::<Option<SharedChannelLocalePolicyPort>>(None);
        assert_eq!(
            router
                .oneshot(request("web-fr", "en"))
                .await
                .unwrap()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert!(
            super::resolve_ws_channel_locale_policy(
                &ctx,
                &channel,
                &RuntimeLocalePreferences::explicit(None)
            )
            .await
            .is_err()
        );
    }

    #[test]
    fn requested_locale_does_not_replace_the_site_default() {
        let policy = LocaleSnapshot {
            publication: None,
            default_locale: "en".into(),
            locales: vec![
                LocaleRecord {
                    locale: "en".into(),
                    is_enabled: true,
                    is_default: true,
                    fallback_locale: None,
                },
                LocaleRecord {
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

        let legacy = LocaleSnapshot {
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
        let short = Arc::new(LocaleSnapshot {
            publication: None,
            default_locale: "en".into(),
            locales: vec![LocaleRecord {
                locale: "en".to_string(),
                is_enabled: true,
                is_default: true,
                fallback_locale: None,
            }],
        });
        let long = Arc::new(LocaleSnapshot {
            publication: None,
            default_locale: "en".into(),
            locales: vec![LocaleRecord {
                locale: "x".repeat(512),
                is_enabled: true,
                is_default: false,
                fallback_locale: Some("y".repeat(512)),
            }],
        });

        assert!(tenant_locale_entry_weight(&key, &long) > tenant_locale_entry_weight(&key, &short));
    }

    async fn load_default(cache: &TenantLocaleCache, tenant_id: Uuid, default: &str) -> String {
        cache
            .get_or_load_with(
                tenant_id,
                || true,
                || async {
                    Ok(LocaleSnapshot {
                        publication: None,
                        default_locale: default.to_owned(),
                        locales: Vec::new(),
                    })
                },
            )
            .await
            .unwrap()
            .default_locale
            .clone()
    }

    #[tokio::test]
    async fn tenant_locale_cache_tracks_hits_misses_and_invalidations() {
        let service = CacheService::from_url(None);
        let cache = TenantLocaleCache::new(&service);
        let tenant_id = Uuid::new_v4();
        assert_eq!(load_default(&cache, tenant_id, "en").await, "en");
        assert_eq!(load_default(&cache, tenant_id, "fr").await, "en");
        cache.invalidate(tenant_id).await;
        assert_eq!(load_default(&cache, tenant_id, "fr").await, "fr");

        let stats = cache.stats();
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.misses, 2);
        assert_eq!(stats.db_queries, 2);
        assert_eq!(stats.invalidations, 1);

        service.retire_value_backends();
        assert!(
            cache
                .get_or_load_with(
                    tenant_id,
                    || true,
                    || async { panic!("retired cache must not start a fill") }
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn tenant_cache_version_rotates_on_tenant_invalidation() {
        let cache = TenantLocaleCache::new(&CacheService::from_url(None));
        let tenant_id = Uuid::new_v4();
        let other_id = Uuid::new_v4();
        let initial = cache.tenant_version(tenant_id).unwrap();
        assert_eq!(load_default(&cache, tenant_id, "en").await, "en");
        assert_eq!(load_default(&cache, other_id, "de").await, "de");
        cache.invalidate(tenant_id).await;
        assert_ne!(initial, cache.tenant_version(tenant_id).unwrap());
        assert_eq!(load_default(&cache, tenant_id, "fr").await, "fr");
        assert_eq!(load_default(&cache, other_id, "fr").await, "de");
    }

    #[tokio::test]
    async fn tenant_cache_version_registry_is_bounded_and_fails_closed_on_exhaustion() {
        let cache = TenantLocaleCache::with_limits(&CacheService::from_url(None), 1024 * 1024, 2);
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
        let cache = TenantLocaleCache::new(&CacheService::from_url(None));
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
                    Ok(LocaleSnapshot {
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
        assert_eq!(load_default(&cache, tenant_id, "en").await, "fr");
    }

    #[tokio::test]
    async fn tenant_locale_cache_rejects_continuous_generation_churn() {
        let cache = TenantLocaleCache::new(&CacheService::from_url(None));
        let tenant_id = Uuid::new_v4();
        let result = cache
            .get_or_load_with(
                tenant_id,
                || true,
                || async {
                    cache.invalidate_all().await;
                    Ok(LocaleSnapshot {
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
        let cache = TenantLocaleCache::new(&CacheService::from_url(None));
        let tenant_id = Uuid::new_v4();
        let cached = cache
            .get_or_load_with(
                tenant_id,
                || true,
                || async {
                    Ok(LocaleSnapshot {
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
                        Ok(LocaleSnapshot {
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
        assert_eq!(load_default(&cache, tenant_id, "fr").await, "en");
    }

    #[tokio::test]
    async fn tenant_locale_cache_retries_when_listener_fails_during_fill() {
        let cache = TenantLocaleCache::new(&CacheService::from_url(None));
        let tenant_id = Uuid::new_v4();
        let ready = std::sync::atomic::AtomicBool::new(true);
        let policy = cache
            .get_or_load_with(
                tenant_id,
                || ready.load(std::sync::atomic::Ordering::Relaxed),
                || async {
                    let was_ready = ready.swap(false, std::sync::atomic::Ordering::Relaxed);
                    Ok(LocaleSnapshot {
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
            negotiate_locale(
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
            LocaleRecord {
                locale: "en".to_string(),
                is_enabled: true,
                is_default: true,
                fallback_locale: None,
            },
            LocaleRecord {
                locale: "ru".to_string(),
                is_enabled: true,
                is_default: false,
                fallback_locale: Some("en".to_string()),
            },
        ];

        assert_eq!(
            negotiate_locale(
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
            LocaleRecord {
                locale: "en".to_string(),
                is_enabled: true,
                is_default: true,
                fallback_locale: None,
            },
            LocaleRecord {
                locale: "de".to_string(),
                is_enabled: false,
                is_default: false,
                fallback_locale: Some("en".to_string()),
            },
        ];

        assert_eq!(
            negotiate_locale(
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
        let locales = vec![LocaleRecord {
            locale: "en".to_string(),
            is_enabled: true,
            is_default: false,
            fallback_locale: None,
        }];

        assert_eq!(
            negotiate_locale(
                &RuntimeLocalePreferences::explicit(resolved.requested_locale.as_deref()),
                &locales,
                "ru",
            ),
            "en"
        );
    }

    #[test]
    fn ranked_browser_preferences_are_admitted_before_site_default() {
        let policy = LocaleSnapshot {
            publication: None,
            default_locale: "en".into(),
            locales: ["en", "fr", "zh-Hant"]
                .into_iter()
                .map(|locale| LocaleRecord {
                    locale: locale.into(),
                    is_enabled: true,
                    is_default: locale == "en",
                    fallback_locale: None,
                })
                .chain(std::iter::once(LocaleRecord {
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
        let policy = LocaleSnapshot {
            publication: None,
            default_locale: "en".into(),
            locales: ["en", "fr", "fr-CA", "ru"]
                .into_iter()
                .map(|locale| LocaleRecord {
                    locale: locale.into(),
                    is_enabled: true,
                    is_default: locale == "en",
                    fallback_locale: None,
                })
                .chain(std::iter::once(LocaleRecord {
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
            let policy = LocaleSnapshot {
                publication: None,
                default_locale: "en".into(),
                locales: ["en", generic, parent]
                    .into_iter()
                    .map(|locale| LocaleRecord {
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
        let locales = vec![LocaleRecord {
            locale: "en".to_string(),
            is_enabled: true,
            is_default: false,
            fallback_locale: None,
        }];

        assert_eq!(
            negotiate_locale(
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
            LocaleRecord {
                locale: "en".to_string(),
                is_enabled: true,
                is_default: true,
                fallback_locale: None,
            },
            LocaleRecord {
                locale: "es".to_string(),
                is_enabled: true,
                is_default: false,
                fallback_locale: None,
            },
            LocaleRecord {
                locale: "fr".to_string(),
                is_enabled: false,
                is_default: false,
                fallback_locale: Some("es".to_string()),
            },
        ];

        assert_eq!(
            negotiate_locale(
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
            LocaleRecord {
                locale: "fr".to_string(),
                is_enabled: false,
                is_default: true,
                fallback_locale: None,
            },
            LocaleRecord {
                locale: "es".to_string(),
                is_enabled: true,
                is_default: false,
                fallback_locale: None,
            },
        ];

        assert_eq!(
            negotiate_locale(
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
        let locales = vec![LocaleRecord {
            locale: "fr".to_string(),
            is_enabled: false,
            is_default: true,
            fallback_locale: None,
        }];

        assert_eq!(
            negotiate_locale(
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
fn selected_channel_negotiates_its_own_ranked_preferences_and_fallback() {
    use rustok_api::RuntimeLocale;
    use rustok_channel_ports::{ChannelLocaleConfiguration, ChannelLocalePolicy};
    let tag = |value| RuntimeLocale::new(value).unwrap();
    let configured = ChannelLocaleConfiguration {
        revision: 1,
        policy: ChannelLocalePolicy {
            locales: vec![tag("ru"), tag("sr-Latn-RS")],
            default_locale: tag("ru"),
            fallbacks: [(tag("sr-Latn-RS"), tag("ru"))].into_iter().collect(),
        },
    };
    let preferences = RuntimeLocalePreferences::from_accept_language("en;q=1,sr-Latn-RS;q=0.8");
    let (locale, admission) = channel_locale_snapshot(&preferences, &configured).unwrap();
    assert_eq!(locale, "sr-Latn-RS");
    assert_eq!(admission.default_locale(), "ru");
    assert_eq!(
        admission.enabled_locales().collect::<Vec<_>>(),
        ["ru", "sr-Latn-RS"]
    );
    assert_eq!(
        channel_locale_snapshot(
            &RuntimeLocalePreferences::explicit(Some("ga-IE")),
            &configured
        )
        .unwrap()
        .0,
        "ru"
    );
}
