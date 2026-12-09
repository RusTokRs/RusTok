use axum::{
    body::Body,
    extract::State,
    http::{Extensions, HeaderMap, Request, request::Parts},
    middleware::Next,
    response::Response,
};
use moka::{Expiry, future::Cache};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

use crate::common::{RustokSettings, extract_effective_host, peer_ip_from_extensions};
use crate::context::{
    ChannelContext, ChannelContextExtension, ChannelResolutionSource, TenantContextExt,
};
use crate::services::channel_cache_invalidation::ChannelCacheInvalidationListenerHandle;
use crate::services::server_runtime_context::ServerRuntimeContext;
use rustok_api::{
    ChannelResolutionOutcome, ChannelResolutionStage, ChannelResolutionTraceStep,
    context::AuthContextExtension, request::ResolvedRequestLocale,
};
use rustok_channel::{
    ChannelResolutionOrigin, ChannelResolver, ChannelTargetType, RequestFacts, ResolutionDecision,
    TargetSurface,
};

/// Host-only facts from the canonical HTTP channel resolution boundary.
/// Keep the selected identity too: a stale cache may not silently move an
/// artifact request to a different channel.
#[derive(Clone)]
pub(crate) struct ArtifactChannelRequest {
    pub facts: RequestFacts,
    pub selected_channel_id: Option<Uuid>,
}

tokio::task_local! {
    static ARTIFACT_CHANNEL_REQUEST: ArtifactChannelRequest;
}

pub(crate) fn artifact_channel_request() -> Option<ArtifactChannelRequest> {
    ARTIFACT_CHANNEL_REQUEST.try_with(Clone::clone).ok()
}

const CHANNEL_ID_HEADER: &str = "X-Channel-ID";
const CHANNEL_SLUG_HEADER: &str = "X-Channel-Slug";
const CHANNEL_CACHE_TTL: Duration = Duration::from_secs(60);
const CHANNEL_NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(10);
const CHANNEL_CACHE_MAX_WEIGHT_BYTES: u64 = 16 * 1024 * 1024;
const CHANNEL_CACHE_MAX_TENANT_VERSIONS: usize = 16 * 1024;
const CHANNEL_RESOLUTION_MAX_ATTEMPTS: usize = 3;

// Keep transport selectors aligned with the authoritative `channels.slug` storage contract.
// The bound is applied before the raw value can reach owner resolution or cached trace data.
const CHANNEL_SLUG_MAX_CHARS: usize = 100;

struct ChannelCacheVersionState {
    next_version: u64,
    default_version: u64,
    tenant_versions: HashMap<Uuid, u64>,
    exhausted: bool,
}

impl Default for ChannelCacheVersionState {
    fn default() -> Self {
        Self {
            next_version: 1,
            default_version: 1,
            tenant_versions: HashMap::new(),
            exhausted: false,
        }
    }
}

impl ChannelCacheVersionState {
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

#[derive(Clone)]
struct ChannelResolutionCache {
    cache: Cache<ChannelCacheKey, CachedChannelResolution>,
    versions: Arc<Mutex<ChannelCacheVersionState>>,
    max_tenant_versions: usize,
}

type ChannelCacheDigest = [u8; 32];

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum ChannelCacheHost {
    Canonical(ChannelCacheDigest),
    Rejected(ChannelCacheDigest),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ChannelCacheKey {
    tenant_id: Uuid,
    version: u64,
    surface: TargetSurface,
    header_channel_id: Option<Uuid>,
    header_channel_slug: Option<ChannelCacheDigest>,
    query_channel_slug: Option<ChannelCacheDigest>,
    host: Option<ChannelCacheHost>,
    oauth_app_id: Option<Uuid>,
    locale: Option<ChannelCacheDigest>,
    name_fallback_locale: Option<ChannelCacheDigest>,
}

#[derive(Clone)]
enum CachedChannelResolution {
    Found(Box<ChannelContext>),
    Missing,
}

impl CachedChannelResolution {
    fn from_decision(decision: ResolutionDecision, facts: &RequestFacts) -> Self {
        resolved_detail_source_and_trace(decision)
            .map(|(detail, source, trace)| {
                let selected_target = match source {
                    ChannelResolutionSource::Host => facts
                        .host
                        .as_deref()
                        .and_then(|host| ChannelTargetType::WebDomain.normalize_value(host))
                        .and_then(|normalized_host| {
                            detail.targets.iter().find(|target| {
                                ChannelTargetType::parse(&target.target_type).is_some_and(
                                    |target_type| target_type.supports_host_resolution(),
                                ) && ChannelTargetType::WebDomain
                                    .normalize_value(&target.value)
                                    .is_some_and(|value| value == normalized_host)
                            })
                        }),
                    _ => None,
                }
                .or_else(|| detail.targets.iter().find(|target| target.is_primary))
                .or_else(|| detail.targets.first());

                Self::Found(Box::new(ChannelContext {
                    id: detail.channel.id,
                    tenant_id: detail.channel.tenant_id,
                    slug: detail.channel.slug,
                    name: detail.channel.name,
                    is_active: detail.channel.is_active,
                    status: detail.channel.status.as_str().to_string(),
                    target_type: selected_target.map(|target| target.target_type.clone()),
                    target_value: selected_target.map(|target| target.value.clone()),
                    settings: detail.channel.settings,
                    resolution_source: source,
                    resolution_trace: trace,
                }))
            })
            .unwrap_or(Self::Missing)
    }
}

struct ChannelCacheExpiry;

impl Expiry<ChannelCacheKey, CachedChannelResolution> for ChannelCacheExpiry {
    fn expire_after_create(
        &self,
        _key: &ChannelCacheKey,
        value: &CachedChannelResolution,
        _created_at: Instant,
    ) -> Option<Duration> {
        Some(ChannelResolutionCache::ttl_for(value))
    }

    fn expire_after_update(
        &self,
        _key: &ChannelCacheKey,
        value: &CachedChannelResolution,
        _updated_at: Instant,
        _duration_until_expiry: Option<Duration>,
    ) -> Option<Duration> {
        Some(ChannelResolutionCache::ttl_for(value))
    }
}

impl ChannelResolutionCache {
    fn new() -> Self {
        Self::with_max_tenant_versions(CHANNEL_CACHE_MAX_TENANT_VERSIONS)
    }

    fn with_max_tenant_versions(max_tenant_versions: usize) -> Self {
        Self {
            cache: Cache::builder()
                .expire_after(ChannelCacheExpiry)
                .weigher(channel_cache_entry_weight)
                .max_capacity(CHANNEL_CACHE_MAX_WEIGHT_BYTES)
                .build(),
            versions: Arc::new(Mutex::new(ChannelCacheVersionState::default())),
            max_tenant_versions: max_tenant_versions.max(1),
        }
    }

    fn ttl_for(value: &CachedChannelResolution) -> Duration {
        match value {
            CachedChannelResolution::Found(_) => CHANNEL_CACHE_TTL,
            CachedChannelResolution::Missing => CHANNEL_NEGATIVE_CACHE_TTL,
        }
    }

    fn tenant_version(&self, tenant_id: Uuid) -> Option<u64> {
        self.versions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .token(tenant_id)
    }

    async fn invalidate_tenant(&self, tenant_id: Uuid) {
        let invalidate_all = self
            .versions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .invalidate(tenant_id, self.max_tenant_versions);
        if invalidate_all {
            self.cache.invalidate_all();
            self.cache.run_pending_tasks().await;
        }
    }

    async fn invalidate_all(&self) {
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
}

fn channel_cache_entry_weight(_key: &ChannelCacheKey, value: &CachedChannelResolution) -> u32 {
    // All key fields, including digests, are stored inline.
    let value_weight = match value {
        CachedChannelResolution::Found(context) => serde_json::to_vec(context)
            .map(|encoded| encoded.len())
            .unwrap_or(std::mem::size_of::<ChannelContext>()),
        CachedChannelResolution::Missing => 1,
    };
    std::mem::size_of::<ChannelCacheKey>()
        .saturating_add(value_weight)
        .clamp(1, u32::MAX as usize) as u32
}

fn channel_cache(ctx: &ServerRuntimeContext) -> Arc<ChannelResolutionCache> {
    if let Some(existing) = ctx.shared_get::<Arc<ChannelResolutionCache>>() {
        existing
    } else {
        let candidate = Arc::new(ChannelResolutionCache::new());
        if ctx.shared_insert_if_absent(candidate.clone()) {
            candidate
        } else {
            ctx.shared_get::<Arc<ChannelResolutionCache>>()
                .unwrap_or(candidate)
        }
    }
}

pub async fn resolve(
    State(ctx): State<ServerRuntimeContext>,
    req: Request<Body>,
    next: Next,
) -> Result<Response, axum::http::StatusCode> {
    tracing::debug!(
        path_group = crate::middleware::http_stack::trace_path_family(req.uri().path()),
        "channel::resolve entry"
    );
    let Some(tenant) = req.extensions().tenant_context().cloned() else {
        tracing::debug!(
            path_group = crate::middleware::http_stack::trace_path_family(req.uri().path()),
            "channel::resolve bypassed: no tenant_context on request"
        );
        return Ok(next.run(req).await);
    };

    let (mut parts, body) = req.into_parts();
    let facts = resolve_request_facts(&ctx, tenant.id, &parts).await?;
    let context = resolve_channel_context_for_facts(&ctx, facts.clone()).await?;
    let selected_channel_id = context.as_ref().map(|context| context.id);
    if let Some(context) = context {
        parts.extensions.insert(ChannelContextExtension(context));
    }
    let req = Request::from_parts(parts, body);

    tracing::debug!(
        path_group = crate::middleware::http_stack::trace_path_family(req.uri().path()),
        "channel::resolve calling next"
    );
    Ok(ARTIFACT_CHANNEL_REQUEST
        .scope(
            ArtifactChannelRequest {
                facts,
                selected_channel_id,
            },
            next.run(req),
        )
        .await)
}

async fn resolve_request_facts(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    parts: &Parts,
) -> Result<RequestFacts, axum::http::StatusCode> {
    let mut facts = build_request_facts(
        tenant_id,
        &parts.headers,
        parts.uri.query(),
        peer_ip_from_extensions(&parts.extensions),
        ctx.settings(),
        &parts.extensions,
    )?;

    // Custom routers or tests that attach AuthContextExtension without
    // HttpUserAdmission still carry oauth_apps.client_id; map it to the internal
    // oauth_apps.id primary key so OAuthAppEquals rules match binding records.
    if facts.oauth_app_id.is_none()
        && parts
            .extensions
            .get::<crate::extractors::auth::HttpUserAdmission>()
            .is_none()
        && let Some(client_id) = parts
            .extensions
            .get::<AuthContextExtension>()
            .and_then(|auth| auth.0.client_id)
    {
        facts.oauth_app_id =
            crate::models::oauth_apps::Entity::find_active_security_by_client_id_scoped(
                ctx.db(),
                tenant_id,
                client_id,
            )
            .await
            .map_err(|error| {
                tracing::error!(
                    %error,
                    tenant_id = %tenant_id,
                    client_id = %client_id,
                    "Failed to resolve OAuth app identity for channel resolution"
                );
                axum::http::StatusCode::INTERNAL_SERVER_ERROR
            })?
            .map(|app| app.id);
    }

    Ok(facts)
}

fn build_request_facts(
    tenant_id: Uuid,
    headers: &HeaderMap,
    query: Option<&str>,
    peer_ip: Option<std::net::IpAddr>,
    settings: &RustokSettings,
    extensions: &Extensions,
) -> Result<RequestFacts, axum::http::StatusCode> {
    let oauth_app_id = extensions
        .get::<crate::extractors::auth::HttpUserAdmission>()
        .and_then(|admission| admission.current_user())
        .and_then(|user| user.oauth_app_id());

    build_request_facts_for_context(
        tenant_id,
        headers,
        query,
        peer_ip,
        settings,
        oauth_app_id,
        ChannelRequestLocales {
            effective: extensions
                .get::<ResolvedRequestLocale>()
                .map(|resolved| resolved.effective_locale.clone()),
            fallback: extensions
                .get::<rustok_api::SiteLocaleAdmission>()
                .map(|policy| policy.default_locale().to_owned())
                .or_else(|| {
                    extensions
                        .tenant_context()
                        .map(|tenant| tenant.default_locale.clone())
                }),
        },
    )
}

pub(crate) struct ChannelRequestLocales {
    pub(crate) effective: Option<String>,
    pub(crate) fallback: Option<String>,
}

/// Build canonical facts for transports that resolve their tenant after the HTTP
/// middleware stack has run (for example GraphQL connection_init).
pub(crate) fn build_request_facts_for_context(
    tenant_id: Uuid,
    headers: &HeaderMap,
    query: Option<&str>,
    peer_ip: Option<std::net::IpAddr>,
    settings: &RustokSettings,
    oauth_app_id: Option<Uuid>,
    locales: ChannelRequestLocales,
) -> Result<RequestFacts, axum::http::StatusCode> {
    Ok(RequestFacts {
        tenant_id,
        surface: TargetSurface::Http,
        header_channel_id: channel_id_from_header(headers)?,
        header_channel_slug: channel_slug_from_header(headers)?,
        query_channel_slug: channel_slug_from_query(query)?,
        host: extract_effective_host(headers, peer_ip, &settings.runtime.request_trust),
        oauth_app_id,
        locale: locales.effective,
        name_fallback_locale: locales.fallback,
    })
}

/// Resolve a channel after the caller has established the request tenant.
///
/// This shares the cache, invalidation fence, and cross-tenant check used by the
/// HTTP middleware so deferred handshakes cannot silently lose channel context
/// or create a weaker resolution path.
pub(crate) async fn resolve_channel_context_for_facts(
    ctx: &ServerRuntimeContext,
    facts: RequestFacts,
) -> Result<Option<ChannelContext>, axum::http::StatusCode> {
    let tenant_id = facts.tenant_id;
    let resolver = ChannelResolver::new(ctx.db_clone());
    let cache = channel_cache(ctx);
    let facts = &facts;
    let resolver = &resolver;
    let cache = cache.as_ref();
    let cached = resolve_at_current_channel_version(ctx, cache, tenant_id, |version| async move {
        let load = async {
            resolver
                .resolve(facts)
                .await
                .map(|decision| CachedChannelResolution::from_decision(decision, facts))
                .map_err(|_error| {
                    tracing::error!(
                        error_code = "channel_resolution_failed",
                        "Channel resolution failed"
                    );
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR
                })
        };
        match version {
            Some(version) => cache
                .cache
                .try_get_with(channel_cache_key_from_facts(facts, version), load)
                .await
                .map_err(|error| *error),
            None => load.await,
        }
    })
    .await?;

    channel_context_from_resolution(cached, tenant_id)
}

/// Durable snapshot for deferred, long-lived transports. A TTL cache entry
/// cannot be paired with a newly read generation: resolve through the owner
/// between two reads of its authoritative invalidation state.
pub(crate) async fn resolve_durable_channel_context(
    ctx: &ServerRuntimeContext,
    facts: RequestFacts,
) -> Result<(Option<ChannelContext>, u64), axum::http::StatusCode> {
    let unavailable = axum::http::StatusCode::SERVICE_UNAVAILABLE;
    let generation = rustok_channel::read_resolution_invalidation_generation(ctx.db())
        .await
        .map_err(|_| unavailable)?;
    let decision = ChannelResolver::new(ctx.db_clone())
        .resolve(&facts)
        .await
        .map_err(|_| unavailable)?;
    if rustok_channel::read_resolution_invalidation_generation(ctx.db())
        .await
        .map_err(|_| unavailable)?
        != generation
    {
        return Err(unavailable);
    }
    let context = channel_context_from_resolution(
        CachedChannelResolution::from_decision(decision, &facts),
        facts.tenant_id,
    )?;
    Ok((context, generation))
}

fn channel_context_from_resolution(
    cached: CachedChannelResolution,
    tenant_id: Uuid,
) -> Result<Option<ChannelContext>, axum::http::StatusCode> {
    match cached {
        CachedChannelResolution::Found(context) if context.tenant_id == tenant_id => {
            Ok(Some(*context))
        }
        CachedChannelResolution::Found(context) => {
            tracing::error!(
                channel_id = %context.id,
                channel_tenant_id = %context.tenant_id,
                request_tenant_id = %tenant_id,
                "Cross-tenant channel resolution detected - failing closed"
            );
            Err(axum::http::StatusCode::FORBIDDEN)
        }
        CachedChannelResolution::Missing => Ok(None),
    }
}

/// A generation-keyed cache prevents later requests from using old entries,
/// but does not fence a request already awaiting an old entry or loader.
/// Recheck after the await, including the uncached path and negative results.
async fn resolve_at_current_channel_version<F, Fut>(
    ctx: &ServerRuntimeContext,
    cache: &ChannelResolutionCache,
    tenant_id: Uuid,
    mut resolve: F,
) -> Result<CachedChannelResolution, axum::http::StatusCode>
where
    F: FnMut(Option<u64>) -> Fut,
    Fut: std::future::Future<Output = Result<CachedChannelResolution, axum::http::StatusCode>>,
{
    for _ in 0..CHANNEL_RESOLUTION_MAX_ATTEMPTS {
        let before = cache.tenant_version(tenant_id);
        let cached_version = before.filter(|_| channel_resolution_cache_usable(ctx));
        let result = resolve(cached_version).await;
        if cache.tenant_version(tenant_id) != before
            || (cached_version.is_some() && !channel_resolution_cache_usable(ctx))
        {
            continue;
        }
        return result;
    }
    tracing::warn!(
        error_code = "channel_resolution_generation_changed",
        "Channel resolution invalidation changed continuously; refusing stale context"
    );
    Err(axum::http::StatusCode::SERVICE_UNAVAILABLE)
}

/// Whether this process may serve channel resolution from its cache.
///
/// The cache is invalidated by an in-process version fence plus the durable
/// generation listener. When the listener is registered but not ready, the durable
/// half of that contract is broken: another replica's channel change would not
/// reach this process, so a cached decision could stay stale indefinitely. In that
/// state the middleware resolves against the owner on every request (correct, just
/// slower) instead of taking the whole replica out of readiness.
///
/// A missing handle is not a failure: embedded hosts and tests have no durable
/// runtime, and there the local fence is the complete invalidation path.
fn channel_resolution_cache_usable(ctx: &ServerRuntimeContext) -> bool {
    match ctx.shared_get::<ChannelCacheInvalidationListenerHandle>() {
        Some(handle) => {
            let ready = handle.is_ready();
            if !ready {
                tracing::debug!(
                    error_code = "channel_resolution_cache_bypassed",
                    "Channel resolution cache bypassed: durable invalidation runtime is not ready"
                );
            }
            ready
        }
        None => true,
    }
}

fn channel_cache_key_from_facts(facts: &RequestFacts, version: u64) -> ChannelCacheKey {
    // Keep this exhaustive so each new request fact triggers a key review.
    let RequestFacts {
        tenant_id,
        surface,
        header_channel_id,
        header_channel_slug,
        query_channel_slug,
        host,
        oauth_app_id,
        locale,
        name_fallback_locale,
    } = facts;
    ChannelCacheKey {
        tenant_id: *tenant_id,
        version,
        surface: *surface,
        header_channel_id: *header_channel_id,
        header_channel_slug: header_channel_slug.as_deref().map(bounded_cache_component),
        query_channel_slug: query_channel_slug.as_deref().map(bounded_cache_component),
        host: host.as_deref().map(cache_host_component),
        oauth_app_id: *oauth_app_id,
        locale: locale.as_deref().map(bounded_cache_component),
        name_fallback_locale: name_fallback_locale.as_deref().map(bounded_cache_component),
    }
}

fn bounded_cache_component(value: &str) -> ChannelCacheDigest {
    Sha256::digest(value.as_bytes()).into()
}

fn cache_host_component(value: &str) -> ChannelCacheHost {
    match ChannelTargetType::WebDomain.normalize_value(value) {
        Some(host) => ChannelCacheHost::Canonical(bounded_cache_component(&host)),
        // A rejected host is echoed verbatim in the decision trace. Trimming
        // it in the key would let another request inherit that trace.
        None => ChannelCacheHost::Rejected(bounded_cache_component(value)),
    }
}

fn bounded_channel_selector(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.chars().count() > CHANNEL_SLUG_MAX_CHARS {
        return None;
    }
    Some(value.to_owned())
}

fn resolved_detail_source_and_trace(
    decision: ResolutionDecision,
) -> Option<(
    rustok_channel::ChannelDetailResponse,
    ChannelResolutionSource,
    Vec<ChannelResolutionTraceStep>,
)> {
    let detail = decision.detail?;
    let source = match decision.source? {
        ChannelResolutionOrigin::HeaderId => ChannelResolutionSource::HeaderId,
        ChannelResolutionOrigin::HeaderSlug => ChannelResolutionSource::HeaderSlug,
        ChannelResolutionOrigin::Query => ChannelResolutionSource::Query,
        ChannelResolutionOrigin::Host => ChannelResolutionSource::Host,
        ChannelResolutionOrigin::Policy => ChannelResolutionSource::Policy,
        ChannelResolutionOrigin::Default => ChannelResolutionSource::Default,
    };

    Some((
        detail,
        source,
        decision.trace.into_iter().map(map_trace_step).collect(),
    ))
}

fn map_trace_step(step: rustok_channel::ResolutionTraceStep) -> ChannelResolutionTraceStep {
    ChannelResolutionTraceStep {
        stage: match step.stage {
            rustok_channel::ResolutionStage::HeaderId => ChannelResolutionStage::HeaderId,
            rustok_channel::ResolutionStage::HeaderSlug => ChannelResolutionStage::HeaderSlug,
            rustok_channel::ResolutionStage::Query => ChannelResolutionStage::Query,
            rustok_channel::ResolutionStage::Host => ChannelResolutionStage::Host,
            rustok_channel::ResolutionStage::Policy => ChannelResolutionStage::Policy,
            rustok_channel::ResolutionStage::Default => ChannelResolutionStage::Default,
        },
        outcome: match step.outcome {
            rustok_channel::ResolutionOutcome::Matched => ChannelResolutionOutcome::Matched,
            rustok_channel::ResolutionOutcome::Miss => ChannelResolutionOutcome::Miss,
            rustok_channel::ResolutionOutcome::Rejected => ChannelResolutionOutcome::Rejected,
        },
        detail: step.detail,
    }
}

fn channel_id_from_header(
    headers: &axum::http::HeaderMap,
) -> Result<Option<Uuid>, axum::http::StatusCode> {
    let mut values = headers.get_all(CHANNEL_ID_HEADER).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.any(|duplicate| duplicate != first) {
        tracing::warn!(
            header = CHANNEL_ID_HEADER,
            error_code = "channel_selector_ambiguous",
            "Conflicting duplicate channel ID headers rejected"
        );
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    let raw = first
        .to_str()
        .map_err(|_| axum::http::StatusCode::BAD_REQUEST)?;
    let channel_id =
        Uuid::parse_str(raw.trim()).map_err(|_| axum::http::StatusCode::BAD_REQUEST)?;
    if channel_id.is_nil() {
        tracing::warn!(
            header = CHANNEL_ID_HEADER,
            error_code = "channel_selector_invalid",
            "Nil channel ID selector rejected"
        );
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    Ok(Some(channel_id))
}

fn channel_slug_from_header(
    headers: &axum::http::HeaderMap,
) -> Result<Option<String>, axum::http::StatusCode> {
    let mut values = headers.get_all(CHANNEL_SLUG_HEADER).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.any(|duplicate| duplicate != first) {
        tracing::warn!(
            header = CHANNEL_SLUG_HEADER,
            error_code = "channel_selector_ambiguous",
            "Conflicting duplicate channel slug headers rejected"
        );
        return Err(axum::http::StatusCode::BAD_REQUEST);
    }
    let raw = first
        .to_str()
        .map_err(|_| axum::http::StatusCode::BAD_REQUEST)?;
    let slug = bounded_channel_selector(raw).ok_or(axum::http::StatusCode::BAD_REQUEST)?;
    Ok(Some(slug))
}

fn channel_slug_from_query(query: Option<&str>) -> Result<Option<String>, axum::http::StatusCode> {
    let Some(query) = query else {
        return Ok(None);
    };
    let mut selected: Option<String> = None;
    for pair in query.split('&') {
        // Use the canonical form parser for parameter names. Decode the
        // selected value strictly: its lossy UTF-8/percent decoding would
        // otherwise turn malformed input into a valid-but-unmatched selector.
        let Some((key, _)) = url::form_urlencoded::parse(pair.as_bytes()).next() else {
            continue;
        };
        if key == "channel" {
            let raw = pair.split_once('=').map_or("", |(_, value)| value);
            let value = decode_channel_query_value(raw)?;
            let parsed =
                bounded_channel_selector(&value).ok_or(axum::http::StatusCode::BAD_REQUEST)?;
            if let Some(existing) = &selected {
                if *existing != parsed {
                    tracing::warn!(
                        error_code = "channel_selector_ambiguous",
                        "Conflicting duplicate channel query parameters rejected"
                    );
                    return Err(axum::http::StatusCode::BAD_REQUEST);
                }
            } else {
                selected = Some(parsed);
            }
        }
    }
    Ok(selected)
}

fn decode_channel_query_value(raw: &str) -> Result<String, axum::http::StatusCode> {
    let bad_request = axum::http::StatusCode::BAD_REQUEST;
    let mut bytes = raw.bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    fn hex_digit(byte: u8) -> Option<u8> {
        (byte as char).to_digit(16).map(|digit| digit as u8)
    }
    while let Some(byte) = bytes.next() {
        match byte {
            b'+' => decoded.push(b' '),
            b'%' => {
                let high = bytes.next().and_then(hex_digit).ok_or(bad_request)?;
                let low = bytes.next().and_then(hex_digit).ok_or(bad_request)?;
                decoded.push((high << 4) | low);
            }
            byte => decoded.push(byte),
        }
    }
    String::from_utf8(decoded).map_err(|_| bad_request)
}

pub async fn invalidate_tenant_channel_cache(ctx: &ServerRuntimeContext, tenant_id: Uuid) {
    channel_cache(ctx).invalidate_tenant(tenant_id).await;
}

/// A worker may retain the process-local cache, never its owning runtime registry.
#[derive(Clone)]
pub(crate) struct ChannelCacheInvalidator(Arc<ChannelResolutionCache>);

impl ChannelCacheInvalidator {
    pub(crate) async fn invalidate_all(&self) {
        self.0.invalidate_all().await;
    }
}

pub(crate) fn channel_cache_invalidator(ctx: &ServerRuntimeContext) -> ChannelCacheInvalidator {
    ChannelCacheInvalidator(channel_cache(ctx))
}

#[cfg(test)]
mod version_registry_tests {
    use super::{
        CHANNEL_RESOLUTION_MAX_ATTEMPTS, CachedChannelResolution, ChannelResolutionCache,
        resolve_at_current_channel_version,
    };
    use crate::services::server_runtime_context::ServerRuntimeContext;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use uuid::Uuid;

    #[tokio::test]
    async fn lookup_retries_after_invalidation_during_load() {
        let ctx =
            ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), Default::default());
        let cache = ChannelResolutionCache::new();
        let tenant = Uuid::new_v4();
        let old_version = cache.tenant_version(tenant);
        let calls = AtomicUsize::new(0);
        let cache_ref = &cache;
        let calls_ref = &calls;
        let result =
            resolve_at_current_channel_version(&ctx, &cache, tenant, |version| async move {
                if calls_ref.fetch_add(1, Ordering::SeqCst) == 0 {
                    assert_eq!(version, old_version);
                    cache_ref.invalidate_tenant(tenant).await;
                    // Even a result from a successfully completed old lookup
                    // must not be used. This includes negative resolutions.
                    Ok(CachedChannelResolution::Missing)
                } else {
                    assert_ne!(version, old_version);
                    Err(axum::http::StatusCode::NOT_FOUND)
                }
            })
            .await;
        assert!(matches!(result, Err(axum::http::StatusCode::NOT_FOUND)));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn continuously_invalidated_lookup_fails_closed_after_bounded_attempts() {
        let ctx =
            ServerRuntimeContext::new(sea_orm::DatabaseConnection::default(), Default::default());
        let cache = ChannelResolutionCache::new();
        let tenant = Uuid::new_v4();
        let calls = AtomicUsize::new(0);
        let cache_ref = &cache;
        let calls_ref = &calls;
        let result = resolve_at_current_channel_version(&ctx, &cache, tenant, |_| async move {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            cache_ref.invalidate_tenant(tenant).await;
            Ok(CachedChannelResolution::Missing)
        })
        .await;
        assert!(matches!(
            result,
            Err(axum::http::StatusCode::SERVICE_UNAVAILABLE)
        ));
        assert_eq!(
            calls.load(Ordering::SeqCst),
            CHANNEL_RESOLUTION_MAX_ATTEMPTS
        );
    }

    #[tokio::test]
    async fn tenant_version_registry_rotates_without_reusing_stale_tokens() {
        let cache = ChannelResolutionCache::with_max_tenant_versions(2);
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let third = Uuid::new_v4();
        let initial_first = cache.tenant_version(first);

        cache.invalidate_tenant(first).await;
        let invalidated_first = cache.tenant_version(first);
        cache.invalidate_tenant(second).await;
        cache.invalidate_tenant(third).await;

        assert_ne!(initial_first, invalidated_first);
        assert_ne!(initial_first, cache.tenant_version(first));
        assert!(cache.tracked_tenant_versions() <= 2);
        assert!(cache.tenant_version(third).is_some());
    }

    #[tokio::test]
    async fn namespace_invalidation_rotates_default_and_tracked_tokens() {
        let cache = ChannelResolutionCache::with_max_tenant_versions(2);
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        cache.invalidate_tenant(first).await;
        let first_before = cache.tenant_version(first);
        let second_before = cache.tenant_version(second);

        cache.invalidate_all().await;

        assert_ne!(first_before, cache.tenant_version(first));
        assert_ne!(second_before, cache.tenant_version(second));
        assert_eq!(cache.tracked_tenant_versions(), 0);
    }

    #[tokio::test]
    async fn repeated_tenant_invalidation_does_not_grow_the_registry() {
        let cache = ChannelResolutionCache::with_max_tenant_versions(2);
        let tenant = Uuid::new_v4();
        for _ in 0..32 {
            cache.invalidate_tenant(tenant).await;
        }
        assert_eq!(cache.tracked_tenant_versions(), 1);
    }

    #[tokio::test]
    async fn version_exhaustion_disables_cache_instead_of_reusing_a_token() {
        let cache = ChannelResolutionCache::with_max_tenant_versions(2);
        let tenant = Uuid::new_v4();
        cache.exhaust_versions();

        cache.invalidate_tenant(tenant).await;

        assert!(cache.tenant_version(tenant).is_none());
        assert_eq!(cache.tracked_tenant_versions(), 0);
    }
}

#[cfg(test)]
#[path = "channel_tests.rs"]
mod tests;
