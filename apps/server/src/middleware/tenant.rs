use axum::{
    body::Body,
    extract::State,
    http::{Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use rustok_api::context::LoginTenant;
use rustok_cache::{
    CacheBackendGenerationSnapshot, CacheEnvelope, CacheKeyBuilder as CanonicalCacheKeyBuilder,
    CacheLoadPolicy, CacheLoadSource, CacheService, CacheTtlPolicy, NegativeCachePolicy,
    SnapshotCache, SnapshotError, cache_backend_generation_snapshot,
};
use rustok_cache_ports::CacheBackend;
use rustok_core::Error as CoreError;
use rustok_tenant::{
    PortActor, PortContext, PortError, PortErrorKind, TenantReadPort, TenantReadProjection,
    TenantReadRequest, TenantReadSelector, TenantService,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fmt, sync::Arc};

use super::{
    tenant_resolution::{
        ResolvedTenantIdentifier, TenantIdentifierKind, TenantResolution, TenantResolutionSource,
        TenantSelection, resolve_explicit_slug, resolve_request,
    },
    tenant_route_policy::{TenantRouteScope, tenant_route_scope},
};
use crate::context::{TenantContext, TenantContextExtension};
use crate::services::server_runtime_context::ServerRuntimeContext;

const TENANT_CACHE_VERSION: &str = "v2";
const TENANT_CONTEXT_SCHEMA_VERSION: u32 = 3;
const TENANT_NEGATIVE_SCHEMA_VERSION: u32 = 1;
const TENANT_CACHE_TTL: Duration = Duration::from_secs(300);
const TENANT_NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(60);
const TENANT_CACHE_MAX_WEIGHT_BYTES: u64 = 16 * 1024 * 1024;
const TENANT_NEGATIVE_CACHE_MAX_WEIGHT_BYTES: u64 = 1024 * 1024;
const TENANT_NEGATIVE_MAX_ENCODED_BYTES: usize = 64 * 1024;
const TENANT_CACHE_LOADER_TIMEOUT: Duration = Duration::from_secs(10);
const TENANT_CACHE_JITTER_PERCENT: u8 = 10;
const TENANT_CACHE_GENERATION_STABILITY_ATTEMPTS: usize = 4;

#[derive(Debug, Clone, Copy, serde::Deserialize, serde::Serialize)]
enum CachedTenantMiss {
    NotFound,
    Disabled,
}

mod serde_json_string {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &serde_json::Value, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let json_str = value.to_string();
        serializer.serialize_str(&json_str)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<serde_json::Value, D::Error>
    where
        D: Deserializer<'de>,
    {
        let json_str = String::deserialize(deserializer)?;
        serde_json::from_str(&json_str).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
pub(crate) struct CachedTenantContext {
    id: uuid::Uuid,
    name: String,
    slug: String,
    domain: Option<String>,
    #[serde(with = "serde_json_string")]
    settings: serde_json::Value,
    default_locale: String,
    is_active: bool,
}

impl From<TenantContext> for CachedTenantContext {
    fn from(context: TenantContext) -> Self {
        Self {
            id: context.id,
            name: context.name,
            slug: context.slug,
            domain: context.domain,
            settings: context.settings,
            default_locale: context.default_locale,
            is_active: context.is_active,
        }
    }
}

impl From<CachedTenantContext> for TenantContext {
    fn from(context: CachedTenantContext) -> Self {
        Self {
            id: context.id,
            name: context.name,
            slug: context.slug,
            domain: context.domain,
            settings: context.settings,
            default_locale: context.default_locale,
            is_active: context.is_active,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum TenantResolutionTransport {
    Http,
    GraphqlWebSocket,
}

impl TenantResolutionTransport {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::GraphqlWebSocket => "graphql_ws",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum TenantContextLoadError {
    InvalidIdentifier(String),
    InvalidAssertion(String),
    InfrastructureUnavailable,
    NotFound,
    Disabled,
    CacheUnavailable(String),
    ClockUnavailable(String),
    BackendUnavailable(String),
}

impl TenantContextLoadError {
    pub(crate) const fn status_code(&self) -> StatusCode {
        match self {
            Self::InvalidIdentifier(_) | Self::InvalidAssertion(_) => StatusCode::BAD_REQUEST,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Disabled => StatusCode::FORBIDDEN,
            Self::InfrastructureUnavailable
            | Self::CacheUnavailable(_)
            | Self::ClockUnavailable(_)
            | Self::BackendUnavailable(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    pub(crate) const fn client_message(&self) -> &'static str {
        match self {
            Self::InvalidIdentifier(_) => "Invalid tenant identifier",
            Self::InvalidAssertion(_) => "Conflicting tenant assertions",
            Self::NotFound => "Tenant not found",
            Self::Disabled => "Tenant is disabled",
            Self::InfrastructureUnavailable
            | Self::CacheUnavailable(_)
            | Self::ClockUnavailable(_)
            | Self::BackendUnavailable(_) => "Failed to resolve tenant",
        }
    }

    const fn metric_outcome(&self) -> &'static str {
        match self {
            Self::InvalidIdentifier(_) => "invalid_identifier",
            Self::InvalidAssertion(_) => "invalid_assertion",
            Self::InfrastructureUnavailable => "infrastructure_unavailable",
            Self::NotFound => "not_found",
            Self::Disabled => "disabled",
            Self::CacheUnavailable(_) => "cache_unavailable",
            Self::ClockUnavailable(_) => "clock_unavailable",
            Self::BackendUnavailable(_) => "backend_unavailable",
        }
    }

    pub(crate) const fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidIdentifier(_) => "invalid_tenant_identifier",
            Self::InvalidAssertion(_) => "conflicting_tenant_assertions",
            Self::NotFound => "tenant_not_found",
            Self::Disabled => "tenant_disabled",
            Self::InfrastructureUnavailable => "tenant_infrastructure_unavailable",
            Self::CacheUnavailable(_) => "tenant_cache_unavailable",
            Self::ClockUnavailable(_) => "tenant_clock_unavailable",
            Self::BackendUnavailable(_) => "tenant_backend_unavailable",
        }
    }

    pub(crate) fn to_response(&self) -> Response {
        rustok_web::HttpError::new(self.status_code(), self.error_code(), self.client_message())
            .into_response()
    }
}

impl fmt::Display for TenantContextLoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidIdentifier(reason) => {
                write!(formatter, "invalid tenant identifier: {reason}")
            }
            Self::InvalidAssertion(reason) => {
                write!(formatter, "invalid tenant assertion: {reason}")
            }
            Self::InfrastructureUnavailable => {
                formatter.write_str("tenant cache infrastructure is unavailable")
            }
            Self::NotFound => formatter.write_str("tenant not found"),
            Self::Disabled => formatter.write_str("tenant is disabled"),
            Self::CacheUnavailable(reason) => {
                write!(formatter, "tenant cache unavailable: {reason}")
            }
            Self::ClockUnavailable(reason) => {
                write!(formatter, "tenant clock unavailable: {reason}")
            }
            Self::BackendUnavailable(reason) => {
                write!(formatter, "tenant backend unavailable: {reason}")
            }
        }
    }
}

impl std::error::Error for TenantContextLoadError {}

impl From<CachedTenantMiss> for TenantContextLoadError {
    fn from(value: CachedTenantMiss) -> Self {
        match value {
            CachedTenantMiss::NotFound => Self::NotFound,
            CachedTenantMiss::Disabled => Self::Disabled,
        }
    }
}

fn tenant_context_from_projection(
    projection: TenantReadProjection,
) -> Result<TenantContext, CachedTenantMiss> {
    if !projection.is_active {
        tracing::warn!(
            tenant_id = %projection.id,
            slug = %projection.slug,
            "Rejecting request for disabled tenant"
        );
        return Err(CachedTenantMiss::Disabled);
    }

    Ok(TenantContext {
        id: projection.id,
        name: projection.name,
        slug: projection.slug,
        domain: projection.domain,
        settings: projection.settings,
        default_locale: projection.default_locale,
        is_active: projection.is_active,
    })
}

/// An envelope schema and key are not proof that its payload belongs to
/// the requested tenant. Apply the same gate to fresh and cached values.
fn validate_loaded_tenant_context(
    context: &TenantContext,
    identifier: &ResolvedTenantIdentifier,
) -> rustok_core::Result<()> {
    let matches_identifier = match identifier {
        ResolvedTenantIdentifier::Uuid(id) => context.id == *id,
        ResolvedTenantIdentifier::Slug(slug) => context.slug == *slug,
        ResolvedTenantIdentifier::Host(host) => context
            .domain
            .as_deref()
            .is_some_and(|domain| domain.eq_ignore_ascii_case(host)),
    };
    if context.id.is_nil() || !matches_identifier {
        return Err(CoreError::Cache(
            "tenant context does not match resolution identifier".to_string(),
        ));
    }
    if !context.is_active {
        return Err(CoreError::Forbidden("tenant disabled".to_string()));
    }
    Ok(())
}

fn tenant_read_request(identifier: &ResolvedTenantIdentifier) -> TenantReadRequest {
    let selector = match identifier {
        ResolvedTenantIdentifier::Uuid(value) => TenantReadSelector::Id(*value),
        ResolvedTenantIdentifier::Slug(value) => TenantReadSelector::Slug(value.clone()),
        ResolvedTenantIdentifier::Host(value) => TenantReadSelector::Domain(value.clone()),
    };

    TenantReadRequest {
        selector,
        include_inactive: true,
    }
}

fn tenant_read_context(identifier: &ResolvedTenantIdentifier) -> PortContext {
    let identity = identifier.value();
    PortContext::new(
        identity.clone(),
        PortActor::service("rustok-server.tenant-resolver"),
        "und",
        format!(
            "tenant-resolver:{}:{}",
            identifier.kind().as_str(),
            identity
        ),
    )
    .with_deadline(TENANT_CACHE_LOADER_TIMEOUT)
}

fn tenant_port_error_to_core_error(error: PortError) -> CoreError {
    match error.kind {
        PortErrorKind::NotFound => CoreError::NotFound(error.message),
        PortErrorKind::Validation => CoreError::Validation(error.message),
        PortErrorKind::Timeout | PortErrorKind::Unavailable | PortErrorKind::InvariantViolation => {
            CoreError::Database(sea_orm::DbErr::Custom(format!(
                "tenant read port failed: {}",
                error.message
            )))
        }
        PortErrorKind::Conflict | PortErrorKind::Forbidden => CoreError::Forbidden(error.message),
    }
}

type TenantSnapshotKey = (u64, ResolvedTenantIdentifier);

#[derive(Debug)]
struct TenantSnapshot {
    context: TenantContext,
    hard_expires_at_unix_ms: Option<u64>,
    encoded_len: usize,
}

fn tenant_snapshot_weight(key: &TenantSnapshotKey, value: &Arc<TenantSnapshot>) -> u32 {
    let selector_bytes = match &key.1 {
        ResolvedTenantIdentifier::Uuid(_) => 0,
        ResolvedTenantIdentifier::Slug(slug) | ResolvedTenantIdentifier::Host(slug) => slug.len(),
    };
    std::mem::size_of::<TenantSnapshotKey>()
        .saturating_add(std::mem::size_of::<TenantSnapshot>())
        .saturating_add(selector_bytes)
        .saturating_add(value.encoded_len)
        .min(u32::MAX as usize) as u32
}

#[derive(Clone)]
pub struct TenantCacheInfrastructure {
    // Only installation identity is pinned. Every selector uses the same cache.
    installed: Arc<tokio::sync::OnceCell<uuid::Uuid>>,
    snapshots: SnapshotCache<TenantSnapshotKey, Arc<TenantSnapshot>>,
    tenant_cache: Arc<dyn CacheBackend>,
    tenant_negative_cache: Arc<dyn CacheBackend>,
    metrics: Arc<TenantCacheMetricsStore>,
    key_builder: TenantCacheKeyBuilder,
    load_policy: CacheLoadPolicy,
    negative_policy: NegativeCachePolicy,
    cache_service: CacheService,
}

#[derive(Debug, Clone)]
struct TenantCacheKeyBuilder {
    version: &'static str,
}

impl TenantCacheKeyBuilder {
    fn new(version: &'static str) -> Self {
        Self { version }
    }

    fn tenant_key(&self, kind: TenantIdentifierKind, value: &str, generation: u64) -> String {
        self.build("resolution", kind, value, generation)
    }

    fn negative_key(&self, kind: TenantIdentifierKind, value: &str, generation: u64) -> String {
        self.build("negative", kind, value, generation)
    }

    fn kind_key(&self, kind: TenantIdentifierKind, value: &str, generation: u64) -> String {
        self.tenant_key(
            kind,
            normalize_identifier_value(kind, value).as_str(),
            generation,
        )
    }

    fn kind_negative_key(
        &self,
        kind: TenantIdentifierKind,
        value: &str,
        generation: u64,
    ) -> String {
        self.negative_key(
            kind,
            normalize_identifier_value(kind, value).as_str(),
            generation,
        )
    }

    // Generation is part of the logical key because a DB fill can overlap a generation
    // rotation. The caller also verifies the same snapshot after the fill; together these
    // rules make a stale fill unreachable from the current generation.
    fn build(
        &self,
        resource: &str,
        kind: TenantIdentifierKind,
        value: &str,
        generation: u64,
    ) -> String {
        CanonicalCacheKeyBuilder::new(
            "rustok-server",
            "runtime",
            "global",
            "tenant",
            self.version,
            resource,
        )
        // INVARIANT: Fixed tenant cache key components are valid.
        .expect("tenant cache fixed key components are valid")
        .named_identity("kind", kind.as_str())
        // INVARIANT: Tenant identifier kind is non-empty.
        .expect("tenant identifier kind is non-empty")
        .named_identity("generation", generation.to_string())
        // INVARIANT: Tenant cache generation is a bounded decimal value.
        .expect("tenant cache generation is a bounded decimal value")
        .hashed(value)
        // INVARIANT: Validated tenant identifier is non-empty.
        .expect("validated tenant identifier is non-empty")
        .build()
    }
}

fn normalize_identifier_value(kind: TenantIdentifierKind, value: &str) -> String {
    match kind {
        TenantIdentifierKind::Host => value.to_lowercase(),
        _ => value.to_string(),
    }
}

/// Process-local counters, independent of the selected data cache backend.
/// Prometheus aggregates replicas; do not switch counter authorities when
/// Redis degrades or recovers, or add network I/O to tenant resolution.
#[derive(Clone, Default)]
struct TenantCacheMetricsStore {
    local_hits: Arc<AtomicU64>,
    local_misses: Arc<AtomicU64>,
    local_negative_hits: Arc<AtomicU64>,
    local_negative_misses: Arc<AtomicU64>,
    local_negative_inserts: Arc<AtomicU64>,
    coalesced_requests: Arc<AtomicU64>,
}

impl TenantCacheMetricsStore {
    fn record(&self, source: CacheLoadSource) {
        match source {
            CacheLoadSource::Hit => {
                self.local_hits.fetch_add(1, Ordering::Relaxed);
            }
            CacheLoadSource::Filled | CacheLoadSource::Coalesced => {
                self.local_misses.fetch_add(1, Ordering::Relaxed);
            }
        }
        if source == CacheLoadSource::Coalesced {
            self.coalesced_requests.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn snapshot(
        &self,
        base: rustok_cache_ports::CacheStats,
        negative: rustok_cache_ports::CacheStats,
    ) -> TenantCacheStats {
        TenantCacheStats {
            hits: self.local_hits.load(Ordering::Relaxed),
            misses: self.local_misses.load(Ordering::Relaxed),
            evictions: base.evictions,
            negative_hits: self.local_negative_hits.load(Ordering::Relaxed),
            negative_misses: self.local_negative_misses.load(Ordering::Relaxed),
            negative_evictions: negative.evictions,
            entries: base.entries,
            negative_entries: negative.entries,
            negative_inserts: self.local_negative_inserts.load(Ordering::Relaxed),
            coalesced_requests: self.coalesced_requests.load(Ordering::Relaxed),
            invalidation_listener_status: 0,
        }
    }
}

impl TenantCacheInfrastructure {
    async fn new(cache_service: &CacheService) -> crate::error::Result<Self> {
        crate::services::tenant_cache_generation::bind_tenant_backend_generations()
            .map_err(|error| crate::error::Error::Cache(error.to_string()))?;

        let ttl = CacheTtlPolicy::deterministic_jitter(
            TENANT_CACHE_TTL,
            TENANT_CACHE_JITTER_PERCENT,
            "tenant-resolution-v2",
        )
        .map_err(|error| crate::error::Error::Cache(error.to_string()))?;
        let load_policy = CacheLoadPolicy::new(ttl)
            .with_loader_timeout(TENANT_CACHE_LOADER_TIMEOUT)
            .map_err(|error| crate::error::Error::Cache(error.to_string()))?;
        let negative_policy = NegativeCachePolicy::deterministic_jittered(
            TENANT_NEGATIVE_SCHEMA_VERSION,
            TENANT_NEGATIVE_CACHE_TTL,
            TENANT_CACHE_JITTER_PERCENT,
            "tenant-negative-v2",
        )
        .map_err(|error| crate::error::Error::Cache(error.to_string()))?
        .with_max_encoded_bytes(TENANT_NEGATIVE_MAX_ENCODED_BYTES)
        .map_err(|error| crate::error::Error::Cache(error.to_string()))?;

        Ok(Self {
            installed: Arc::default(),
            snapshots: cache_service.snapshot_cache(
                TENANT_CACHE_TTL,
                TENANT_CACHE_MAX_WEIGHT_BYTES,
                tenant_snapshot_weight,
                |snapshot| snapshot.hard_expires_at_unix_ms,
            ),
            tenant_cache: cache_service
                .backend_weighted(
                    &format!("tenant-cache:{}:data", TENANT_CACHE_VERSION),
                    TENANT_CACHE_TTL,
                    TENANT_CACHE_MAX_WEIGHT_BYTES,
                )
                .await,
            tenant_negative_cache: cache_service
                .backend_weighted(
                    &format!("tenant-cache:{}:negative", TENANT_CACHE_VERSION),
                    TENANT_NEGATIVE_CACHE_TTL,
                    TENANT_NEGATIVE_CACHE_MAX_WEIGHT_BYTES,
                )
                .await,
            metrics: Arc::new(TenantCacheMetricsStore::default()),
            key_builder: TenantCacheKeyBuilder::new(TENANT_CACHE_VERSION),
            load_policy,
            negative_policy,
            cache_service: cache_service.clone(),
        })
    }

    async fn check_negative(
        &self,
        cache_key: &str,
    ) -> Result<Option<CachedTenantMiss>, TenantContextLoadError> {
        let cached = self
            .cache_service
            .get_negative::<CachedTenantMiss>(
                Arc::clone(&self.tenant_negative_cache),
                cache_key,
                &self.negative_policy,
            )
            .await
            .map_err(|error| TenantContextLoadError::CacheUnavailable(error.to_string()))?;

        if let Some(hit) = cached {
            self.metrics
                .local_negative_hits
                .fetch_add(1, Ordering::Relaxed);
            return Ok(Some(hit.reason));
        }

        self.metrics
            .local_negative_misses
            .fetch_add(1, Ordering::Relaxed);
        Ok(None)
    }

    async fn set_negative(
        &self,
        cache_key: String,
        reason: CachedTenantMiss,
    ) -> Result<(), TenantContextLoadError> {
        self.cache_service
            .store_negative(
                Arc::clone(&self.tenant_negative_cache),
                cache_key,
                reason,
                current_unix_ms()
                    .map_err(|error| TenantContextLoadError::ClockUnavailable(error.to_string()))?,
                None,
                &self.negative_policy,
            )
            .await
            .map_err(|error| TenantContextLoadError::CacheUnavailable(error.to_string()))?;
        self.metrics
            .local_negative_inserts
            .fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    async fn get_or_load_with_coalescing<F, Fut>(
        &self,
        cache_key: &str,
        identifier: &ResolvedTenantIdentifier,
        loader: F,
    ) -> Result<Arc<TenantSnapshot>, TenantContextLoadError>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = rustok_core::Result<TenantContext>>,
    {
        let cache_ttl = self
            .load_policy
            .ttl
            .ttl_for(cache_key)
            .unwrap_or(TENANT_CACHE_TTL);
        let result = self
            .cache_service
            .load_enveloped_or_fill(
                Arc::clone(&self.tenant_cache),
                cache_key,
                TENANT_CONTEXT_SCHEMA_VERSION,
                self.load_policy.clone(),
                || async move {
                    let context = loader().await?;
                    validate_loaded_tenant_context(&context, identifier)?;
                    let cached = CachedTenantContext::from(context);
                    let generated_at = current_unix_ms().map_err(|error| {
                        CoreError::Cache(format!("tenant cache timestamp creation failed: {error}"))
                    })?;
                    CacheEnvelope::new(TENANT_CONTEXT_SCHEMA_VERSION, generated_at, cached)
                        .and_then(|envelope| {
                            envelope.with_expirations(
                                None,
                                Some(generated_at.saturating_add(duration_millis_ceil(cache_ttl))),
                            )
                        })
                        .map_err(cache_envelope_error_to_core)
                },
            )
            .await
            .map_err(core_error_to_load_error)?;

        self.metrics.record(result.source);
        let context = TenantContext::from(result.value);
        validate_loaded_tenant_context(&context, identifier).map_err(core_error_to_load_error)?;
        Ok(Arc::new(TenantSnapshot {
            context,
            hard_expires_at_unix_ms: result.hard_expires_at_unix_ms,
            encoded_len: result.encoded_len,
        }))
    }
}

/// Reconcile Installer evidence before admitting a tenant-aware host.
pub async fn validate_persisted_tenant_profile(
    ctx: &ServerRuntimeContext,
) -> crate::error::Result<()> {
    use crate::{common::settings::TenantRuntimeProfile, error::Error};

    let root = rustok_installer_persistence::InstallerPersistenceService::new(ctx.db_clone())
        .reconcile_root_tenant()
        .await?;
    if ctx.settings().tenant.profile == TenantRuntimeProfile::SingleTenant
        && let Some(root) = root
    {
        if ctx
            .settings()
            .tenant
            .default_id
            .is_some_and(|configured| configured != root)
        {
            return Err(Error::Message(
                "single-tenant default must match the Root Tenant".into(),
            ));
        }
        let tenant = rustok_tenant::TenantService::new(ctx.db_clone());
        if tenant
            .has_other_tenants(root)
            .await
            .map_err(|error| Error::Message(error.to_string()))?
        {
            return Err(Error::Message(
                "single-tenant routing would hide other tenants".into(),
            ));
        }
    }
    Ok(())
}

pub async fn init_tenant_cache_infrastructure(
    ctx: &ServerRuntimeContext,
    cache_service: &CacheService,
) -> crate::error::Result<()> {
    ctx.shared_insert_if_absent(cache_service.clone());
    let canonical_cache_service = ctx.shared_get::<CacheService>().ok_or_else(|| {
        crate::error::Error::Cache("tenant cache service is unavailable".to_string())
    })?;

    if ctx.shared_contains::<Arc<TenantCacheInfrastructure>>() {
        return Ok(());
    }

    let infrastructure = TenantCacheInfrastructure::new(&canonical_cache_service).await?;
    ctx.shared_insert_if_absent(Arc::new(infrastructure));
    Ok(())
}

fn tenant_infra(ctx: &ServerRuntimeContext) -> Option<Arc<TenantCacheInfrastructure>> {
    ctx.shared_get::<Arc<TenantCacheInfrastructure>>()
}

impl TenantCacheInfrastructure {
    async fn identity(
        &self,
        ctx: &ServerRuntimeContext,
    ) -> Result<uuid::Uuid, TenantContextLoadError> {
        if let Some(id) = ctx.settings().tenant.default_id {
            return Ok(id);
        }
        self.installed
            .get_or_try_init(|| async {
                let installer =
                    rustok_installer_persistence::InstallerPersistenceService::new(ctx.db_clone());
                tokio::time::timeout(
                    TENANT_CACHE_LOADER_TIMEOUT,
                    installer.reconcile_root_tenant(),
                )
                .await
                .map_err(|_| {
                    TenantContextLoadError::BackendUnavailable(
                        "installation lookup timed out".into(),
                    )
                })?
                .map_err(|error| TenantContextLoadError::BackendUnavailable(error.to_string()))?
                .ok_or(TenantContextLoadError::InfrastructureUnavailable)
            })
            .await
            .copied()
    }

    /// Runs only on a decoded snapshot miss. The service coalesces concurrent
    /// callers, including negative lookups, before any backend key is built.
    async fn load_snapshot(
        &self,
        ctx: &ServerRuntimeContext,
        identifier: &ResolvedTenantIdentifier,
        generation: CacheBackendGenerationSnapshot,
    ) -> Result<Arc<TenantSnapshot>, TenantContextLoadError> {
        let value = identifier.value();
        let negative_key =
            self.key_builder
                .kind_negative_key(identifier.kind(), &value, generation.generation);
        if let Some(reason) = self.check_negative(&negative_key).await? {
            return Err(reason.into());
        }
        let cache_key = self
            .key_builder
            .kind_key(identifier.kind(), &value, generation.generation);
        self.get_or_load_with_coalescing(&cache_key, identifier, || async {
            match load_tenant_from_owner(ctx, identifier).await? {
                Ok(context) => Ok(context),
                Err(reason) => {
                    if ready_tenant_cache_generation(ctx)
                        .map_err(|err| CoreError::Cache(err.to_string()))?
                        == Some(generation)
                        && let Err(error) = self.set_negative(negative_key.clone(), reason).await
                    {
                        tracing::warn!(
                            %error,
                            error_code = "tenant_negative_cache_write_failed",
                            "Tenant negative cache write failed"
                        );
                    }
                    Err(tenant_cache_miss_error(reason))
                }
            }
        })
        .await
    }
}

async fn read_active_tenant(
    ctx: &ServerRuntimeContext,
    identifier: &ResolvedTenantIdentifier,
) -> Result<TenantContext, TenantContextLoadError> {
    tokio::time::timeout(
        TENANT_CACHE_LOADER_TIMEOUT,
        load_tenant_from_owner(ctx, identifier),
    )
    .await
    .map_err(|_| {
        TenantContextLoadError::BackendUnavailable("tenant owner lookup timed out".into())
    })?
    .map_err(core_error_to_load_error)?
    .map_err(Into::into)
}

pub(crate) async fn load_tenant_context(
    ctx: &ServerRuntimeContext,
    selection: &TenantSelection,
) -> Result<TenantContext, TenantContextLoadError> {
    let infra = tenant_infra(ctx).ok_or(TenantContextLoadError::InfrastructureUnavailable)?;
    let fixed;
    let identifier = match selection {
        TenantSelection::Fixed => {
            fixed = ResolvedTenantIdentifier::Uuid(infra.identity(ctx).await?);
            &fixed
        }
        TenantSelection::Request(identifier) => identifier,
    };

    for _attempt in 0..TENANT_CACHE_GENERATION_STABILITY_ATTEMPTS {
        let Some(generation) = ready_tenant_cache_generation(ctx)? else {
            return read_active_tenant(ctx, identifier).await;
        };
        let result = infra
            .snapshots
            .try_get_with(
                (generation.generation, identifier.clone()),
                infra.load_snapshot(ctx, identifier, generation),
            )
            .await;
        // Old fills remain unreachable after a rotation. Fence failures and
        // negative results too, since they refer to the same selector.
        if ready_tenant_cache_generation(ctx)? != Some(generation) {
            continue;
        }
        let (snapshot, source) = result.map_err(|error| match error {
            SnapshotError::Cache(error) => {
                TenantContextLoadError::CacheUnavailable(error.to_string())
            }
            SnapshotError::Load(error) => (*error).clone(),
        })?;
        // The inner load already recorded the serialized hit or owner fill.
        if source != CacheLoadSource::Filled {
            infra.metrics.record(source);
        }
        validate_loaded_tenant_context(&snapshot.context, identifier)
            .map_err(core_error_to_load_error)?;
        return Ok(snapshot.context.clone());
    }
    Err(TenantContextLoadError::BackendUnavailable(
        "tenant cache generation changed continuously during resolution".to_string(),
    ))
}

async fn load_tenant_from_owner(
    ctx: &ServerRuntimeContext,
    identifier: &ResolvedTenantIdentifier,
) -> rustok_core::Result<Result<TenantContext, CachedTenantMiss>> {
    let service = TenantService::new(ctx.db_clone());
    let tenant_request = tenant_read_request(identifier);
    let tenant_port_context = tenant_read_context(identifier);
    match service
        .read_tenant(tenant_port_context, tenant_request)
        .await
    {
        Ok(projection) => {
            let context = tenant_context_from_projection(projection);
            if let Ok(active) = &context {
                validate_loaded_tenant_context(active, identifier)?;
            }
            Ok(context)
        }
        Err(error) if error.kind == PortErrorKind::NotFound => Ok(Err(CachedTenantMiss::NotFound)),
        Err(error) => Err(tenant_port_error_to_core_error(error)),
    }
}

fn tenant_cache_miss_error(reason: CachedTenantMiss) -> CoreError {
    match reason {
        CachedTenantMiss::NotFound => CoreError::NotFound("tenant not found".to_string()),
        CachedTenantMiss::Disabled => CoreError::Forbidden("tenant disabled".to_string()),
    }
}

fn ready_tenant_cache_generation(
    ctx: &ServerRuntimeContext,
) -> Result<Option<CacheBackendGenerationSnapshot>, TenantContextLoadError> {
    let generation = tenant_cache_generation_snapshot()?;
    Ok((generation.trusted
        && crate::services::tenant_cache_generation::tenant_routing_cache_ready(ctx))
    .then_some(generation))
}

fn tenant_cache_generation_snapshot()
-> Result<CacheBackendGenerationSnapshot, TenantContextLoadError> {
    cache_backend_generation_snapshot(
        crate::services::tenant_cache_generation::TENANT_CACHE_BACKEND_PREFIX,
    )
    .map_err(|error| {
        TenantContextLoadError::BackendUnavailable(format!(
            "tenant cache generation snapshot unavailable: {error}"
        ))
    })
}

fn record_resolution_outcome(
    transport: TenantResolutionTransport,
    source: TenantResolutionSource,
    outcome: &str,
) {
    rustok_telemetry::metrics::record_tenant_resolution(
        transport.as_str(),
        source.as_str(),
        outcome,
    );
}

async fn load_resolved_tenant_context(
    ctx: &ServerRuntimeContext,
    resolution: &TenantResolution,
    transport: TenantResolutionTransport,
) -> Result<TenantContext, TenantContextLoadError> {
    let result: Result<TenantContext, TenantContextLoadError> = async {
        let context = load_tenant_context(ctx, &resolution.selection).await?;
        resolution
            .validate_resolved_slug(&context.slug)
            .map_err(|error| TenantContextLoadError::InvalidAssertion(error.to_string()))?;
        Ok(context)
    }
    .await;

    let outcome = match &result {
        Ok(_) => "success",
        Err(error) => error.metric_outcome(),
    };
    record_resolution_outcome(transport, resolution.source, outcome);
    result
}

pub(crate) async fn resolve_tenant_context_by_slug(
    ctx: &ServerRuntimeContext,
    slug: &str,
) -> Result<TenantContext, TenantContextLoadError> {
    let resolution = resolve_explicit_slug(slug, ctx.settings()).map_err(|error| match error {
        super::tenant_resolution::TenantResolutionError::InvalidPolicy(_) => {
            TenantContextLoadError::InfrastructureUnavailable
        }
        _ => TenantContextLoadError::InvalidIdentifier(error.to_string()),
    })?;
    load_resolved_tenant_context(
        ctx,
        &resolution,
        TenantResolutionTransport::GraphqlWebSocket,
    )
    .await
}

/// Discovery has no incoming tenant assertion. Never enumerate workspaces.
pub(crate) async fn login_options(
    ctx: &ServerRuntimeContext,
) -> Result<LoginTenant, TenantContextLoadError> {
    if ctx.settings().tenant.profile.derives_tenant_from_request() {
        return Ok(LoginTenant::Select);
    }
    let tenant = load_tenant_context(ctx, &TenantSelection::Fixed).await?;
    Ok(LoginTenant::Fixed { slug: tenant.slug })
}

pub async fn resolve(
    State(ctx): State<ServerRuntimeContext>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    tracing::debug!(
        path_group = super::http_stack::trace_path_family(req.uri().path()),
        "tenant::resolve entry"
    );
    match tenant_route_scope(req.uri().path()) {
        TenantRouteScope::TenantBound => {}
        TenantRouteScope::GlobalOperator | TenantRouteScope::SelfResolvingHandshake => {
            tracing::debug!(
                path_group = super::http_stack::trace_path_family(req.uri().path()),
                "tenant::resolve bypassed (global/handshake)"
            );
            return next.run(req).await;
        }
    }

    let settings = ctx.settings();
    let resolution = match resolve_request(&req, settings) {
        Ok(res) => res,
        Err(error) => {
            tracing::warn!(
                path_group = super::http_stack::trace_path_family(req.uri().path()),
                failure_code = "tenant_resolution_failed",
                "Tenant resolution failed"
            );
            return error.to_response();
        }
    };

    if resolution.source == TenantResolutionSource::DevelopmentFallback {
        tracing::warn!(
            path_group = super::http_stack::trace_path_family(req.uri().path()),
            header_name = %settings.tenant.header_name,
            tenant_id = %settings.tenant.development_default_id(),
            "Using explicitly configured development default-tenant fallback"
        );
    }

    let context = match load_resolved_tenant_context(
        &ctx,
        &resolution,
        TenantResolutionTransport::Http,
    )
    .await
    {
        Ok(context) => context,
        Err(error) => {
            tracing::warn!(
                path_group = super::http_stack::trace_path_family(req.uri().path()),
                failure_code = "tenant_context_load_failed",
                "Tenant context loading failed"
            );
            return error.to_response();
        }
    };

    tracing::debug!(
        path_group = super::http_stack::trace_path_family(req.uri().path()),
        tenant_slug = %context.slug,
        "tenant::resolve successful, inserting context and calling next"
    );
    // Embedded SSR already has the admitted request. Do not call our own
    // public discovery route or expose the rest of the tenant to the form.
    if req.uri().path().trim_end_matches('/') == "/admin/login" {
        let binding = match resolution.selection {
            TenantSelection::Fixed => LoginTenant::Fixed {
                slug: context.slug.clone(),
            },
            TenantSelection::Request(_) => LoginTenant::Select,
        };
        req.extensions_mut().insert(binding);
    }
    req.extensions_mut().insert(TenantContextExtension(context));
    next.run(req).await
}

#[derive(Debug, Clone, Copy)]
pub struct TenantCacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub negative_hits: u64,
    pub negative_misses: u64,
    pub negative_evictions: u64,
    pub entries: u64,
    pub negative_entries: u64,
    pub negative_inserts: u64,
    pub coalesced_requests: u64,
    pub invalidation_listener_status: i64,
}

pub async fn tenant_cache_stats(ctx: &ServerRuntimeContext) -> TenantCacheStats {
    let Some(infra) = tenant_infra(ctx) else {
        return TenantCacheStats {
            hits: 0,
            misses: 0,
            evictions: 0,
            negative_hits: 0,
            negative_misses: 0,
            negative_evictions: 0,
            entries: 0,
            negative_entries: 0,
            negative_inserts: 0,
            coalesced_requests: 0,
            invalidation_listener_status: 0,
        };
    };

    let stats = infra.tenant_cache.stats();
    let negative_stats = infra.tenant_negative_cache.stats();
    infra.metrics.snapshot(stats, negative_stats)
}

fn core_error_to_load_error(error: CoreError) -> TenantContextLoadError {
    match error {
        CoreError::NotFound(_) => TenantContextLoadError::NotFound,
        CoreError::Forbidden(_) => TenantContextLoadError::Disabled,
        CoreError::Validation(reason) => TenantContextLoadError::InvalidIdentifier(reason),
        CoreError::Cache(reason) => TenantContextLoadError::CacheUnavailable(reason),
        other => TenantContextLoadError::BackendUnavailable(other.to_string()),
    }
}

fn cache_envelope_error_to_core(error: rustok_cache::CacheEnvelopeError) -> CoreError {
    CoreError::Cache(format!("tenant cache envelope error: {error}"))
}

fn current_unix_ms() -> Result<u64, std::time::SystemTimeError> {
    unix_ms_at(SystemTime::now())
}

pub(crate) fn unix_ms_at(time: SystemTime) -> Result<u64, std::time::SystemTimeError> {
    Ok(time
        .duration_since(UNIX_EPOCH)?
        .as_millis()
        .min(u128::from(u64::MAX)) as u64)
}

fn duration_millis_ceil(duration: Duration) -> u64 {
    if duration.is_zero() {
        return 0;
    }
    duration
        .as_nanos()
        .saturating_add(999_999)
        .checked_div(1_000_000)
        .unwrap_or(u128::MAX)
        .min(u128::from(u64::MAX)) as u64
}

#[cfg(test)]
#[path = "tenant_tests.rs"]
mod invalidation_tests;
