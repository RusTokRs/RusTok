use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use futures_util::StreamExt;
use reqwest::{Client, RequestBuilder, Response, header::ACCEPT_LANGUAGE};
use rustok_cache::LocalCache;
use rustok_core::ModuleRegistry;
use rustok_modules::{normalize_module_marketplace_slug, normalize_module_registry_id};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use url::Url;

use crate::error::Error;
use crate::modules::{CatalogManifestModule, CatalogModuleVersion, ModulesManifest};
use crate::services::marketplace_catalog::{
    MarketplaceCatalogProvider, MarketplaceCatalogQuery, MarketplaceProviderHealthSnapshot,
    MarketplaceProviderHealthStatus, MarketplaceRegistryLocale, REGISTRY_CATALOG_SCHEMA_VERSION,
    RegistryCatalogModule, RegistryCatalogResponse, RegistryCatalogVersion,
    registry_catalog_module_path, registry_catalog_path,
};

const DEFAULT_REGISTRY_TIMEOUT_MS: u64 = 3_000;
const DEFAULT_REGISTRY_CACHE_TTL_SECS: u64 = 60;
const DEFAULT_REGISTRY_CACHE_MAX_WEIGHT_BYTES: u64 = 16 * 1024 * 1024;
const DEFAULT_REGISTRY_RESPONSE_MAX_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_REGISTRY_MAX_CONCURRENT_FETCHES: usize = 16;
const REGISTRY_CATALOG_PAGE_SIZE: usize = 100;
const MAX_REGISTRY_CATALOG_PAGES: usize = 16;
const REGISTRY_CATALOG_TOTAL_COUNT_HEADER: &str = "x-total-count";
const MAX_REGISTRY_CACHE_KEY_COMPONENT_BYTES: usize = 4 * 1024;
const REGISTRY_CACHE_KEY_PREFIX: &str = "registry-catalog";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MarketplaceRegistryConfig {
    id: String,
    url: String,
}

#[derive(Clone)]
struct CachedRegistryCatalog {
    modules: Arc<Vec<CatalogManifestModule>>,
    encoded_bytes: usize,
}

impl CachedRegistryCatalog {
    fn new(modules: Vec<CatalogManifestModule>, encoded_bytes: usize) -> Self {
        Self {
            modules: Arc::new(modules),
            encoded_bytes,
        }
    }
}

fn cached_registry_catalog_weight(key: &str, value: &Arc<CachedRegistryCatalog>) -> u32 {
    key.len()
        .saturating_add(value.encoded_bytes)
        .saturating_add(std::mem::size_of::<CachedRegistryCatalog>())
        .clamp(1, u32::MAX as usize) as u32
}

#[derive(Clone, Copy)]
struct RegistryReadBudget {
    timeout: Duration,
    max_response_bytes: usize,
}

struct RegistryProviderHealth {
    status: MarketplaceProviderHealthStatus,
    last_success_unix_ms: Option<u64>,
    consecutive_failures: u64,
}

/// Registry-backed marketplace provider with bounded keys, response bodies and cache weight.
pub struct HardenedRegistryMarketplaceProvider {
    registry_id: String,
    registry_url: Option<String>,
    client: Client,
    catalog_cache: LocalCache<String, Arc<CachedRegistryCatalog>>,
    read_budget: RegistryReadBudget,
    fetch_permits: Arc<Semaphore>,
    saturated_fetches: Arc<AtomicU64>,
    health: Mutex<RegistryProviderHealth>,
}

impl HardenedRegistryMarketplaceProvider {
    pub fn from_env() -> Result<Vec<Self>, Error> {
        let encoded_configs = match std::env::var("RUSTOK_MARKETPLACE_REGISTRIES") {
            Ok(value) if !value.trim().is_empty() => value,
            Ok(_) | Err(std::env::VarError::NotPresent) => return Ok(Vec::new()),
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(Error::Message(
                    "RUSTOK_MARKETPLACE_REGISTRIES must be valid Unicode".to_string(),
                ));
            }
        };
        let configs = parse_marketplace_registry_configs(&encoded_configs).map_err(|error| {
            Error::Message(format!("invalid RUSTOK_MARKETPLACE_REGISTRIES: {error}"))
        })?;

        let timeout_ms = positive_env_u64(
            "RUSTOK_MARKETPLACE_REGISTRY_TIMEOUT_MS",
            DEFAULT_REGISTRY_TIMEOUT_MS,
        );
        let cache_ttl_secs = positive_env_u64(
            "RUSTOK_MARKETPLACE_REGISTRY_CACHE_TTL_SECS",
            DEFAULT_REGISTRY_CACHE_TTL_SECS,
        );
        let cache_max_weight_bytes = positive_env_u64(
            "RUSTOK_MARKETPLACE_REGISTRY_CACHE_MAX_BYTES",
            DEFAULT_REGISTRY_CACHE_MAX_WEIGHT_BYTES,
        );
        let max_response_bytes = positive_env_usize(
            "RUSTOK_MARKETPLACE_REGISTRY_RESPONSE_MAX_BYTES",
            DEFAULT_REGISTRY_RESPONSE_MAX_BYTES,
        );
        let max_concurrent_fetches = validate_registry_fetch_capacity(positive_env_usize(
            "RUSTOK_MARKETPLACE_REGISTRY_MAX_CONCURRENT_FETCHES",
            DEFAULT_REGISTRY_MAX_CONCURRENT_FETCHES,
        ))?;
        let client = Client::builder()
            .timeout(Duration::from_millis(timeout_ms))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| {
                Error::Message(format!(
                    "failed to construct bounded marketplace registry client: {error}"
                ))
            })?;
        Ok(configs
            .into_iter()
            .map(|(registry_id, registry_url)| {
                Self::new_with_identity(
                    registry_id,
                    Some(registry_url),
                    client.clone(),
                    Duration::from_secs(cache_ttl_secs),
                    cache_max_weight_bytes,
                    RegistryReadBudget {
                        timeout: Duration::from_millis(timeout_ms),
                        max_response_bytes,
                    },
                    max_concurrent_fetches,
                )
            })
            .collect())
    }

    #[cfg(test)]
    fn new(
        registry_url: Option<String>,
        client: Client,
        cache_ttl: Duration,
        cache_max_weight_bytes: u64,
        max_response_bytes: usize,
        max_concurrent_fetches: usize,
    ) -> Self {
        Self::new_with_identity(
            "registry".to_string(),
            registry_url,
            client,
            cache_ttl,
            cache_max_weight_bytes,
            RegistryReadBudget {
                timeout: Duration::from_millis(DEFAULT_REGISTRY_TIMEOUT_MS),
                max_response_bytes,
            },
            max_concurrent_fetches,
        )
    }

    fn new_with_identity(
        registry_id: String,
        registry_url: Option<String>,
        client: Client,
        cache_ttl: Duration,
        cache_max_weight_bytes: u64,
        read_budget: RegistryReadBudget,
        max_concurrent_fetches: usize,
    ) -> Self {
        let catalog_cache =
            LocalCache::weighted(cache_ttl, cache_max_weight_bytes, |key: &String, value| {
                cached_registry_catalog_weight(key, value)
            });
        Self {
            registry_id,
            health: Mutex::new(RegistryProviderHealth {
                status: if registry_url.is_some() {
                    MarketplaceProviderHealthStatus::Unknown
                } else {
                    MarketplaceProviderHealthStatus::Disabled
                },
                last_success_unix_ms: None,
                consecutive_failures: 0,
            }),
            registry_url,
            client,
            catalog_cache,
            read_budget: RegistryReadBudget {
                max_response_bytes: read_budget.max_response_bytes.max(1),
                ..read_budget
            },
            fetch_permits: Arc::new(Semaphore::new(max_concurrent_fetches.max(1))),
            saturated_fetches: Arc::new(AtomicU64::new(0)),
        }
    }

    fn health_state(&self) -> MutexGuard<'_, RegistryProviderHealth> {
        // No I/O or callbacks run under the lock; the snapshot is safe to read
        // even if another task panicked while holding it.
        self.health
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn mark_success(&self) {
        let mut health = self.health_state();
        health.status = MarketplaceProviderHealthStatus::Ready;
        health.last_success_unix_ms = u64::try_from(Utc::now().timestamp_millis())
            .ok()
            .filter(|timestamp| *timestamp > 0);
        health.consecutive_failures = 0;
    }

    fn mark_failure(&self) {
        let mut health = self.health_state();
        health.status = MarketplaceProviderHealthStatus::Degraded;
        health.consecutive_failures = health.consecutive_failures.saturating_add(1);
    }

    fn record_fetch<T>(&self, result: anyhow::Result<T>) -> anyhow::Result<T> {
        if result.is_ok() {
            self.mark_success();
        } else {
            self.mark_failure();
        }
        result
    }

    pub(super) fn provider_health(&self) -> MarketplaceProviderHealthSnapshot {
        let health = self.health_state();
        MarketplaceProviderHealthSnapshot {
            provider: self.provider_key().to_string(),
            status: health.status,
            last_success_unix_ms: health.last_success_unix_ms,
            consecutive_failures: health.consecutive_failures,
        }
    }

    async fn load_catalog(
        &self,
        registry_url: &str,
        query: &MarketplaceCatalogQuery,
    ) -> anyhow::Result<Arc<CachedRegistryCatalog>> {
        let cache_key = registry_catalog_cache_key(&self.registry_id, registry_url, query)?;
        self.catalog_cache
            .try_get_with(cache_key, async {
                let _permit = try_acquire_fetch_permit(
                    Arc::clone(&self.fetch_permits),
                    &self.saturated_fetches,
                )?;
                // Cache hits/coalesced waiters do not independently observe the
                // registry. Record exactly one outcome after the admitted load.
                // Keep one permit and deadline for the entire paged read.
                let result = tokio::time::timeout(
                    self.read_budget.timeout,
                    fetch_catalog(
                        &self.client,
                        &self.registry_id,
                        registry_url,
                        query,
                        self.read_budget.max_response_bytes,
                    ),
                )
                .await
                .map_err(|_| anyhow::anyhow!("marketplace registry catalog fetch timed out"))
                .flatten();
                self.record_fetch(result)
            })
            .await
            .map_err(|error| anyhow::anyhow!(error.to_string()))
    }

    async fn fetch_module(
        &self,
        registry_url: &str,
        slug: &str,
        locale: &MarketplaceRegistryLocale,
    ) -> anyhow::Result<Option<CatalogManifestModule>> {
        validate_cache_key_component("registry_url", registry_url)?;
        let slug = rustok_modules::normalize_module_marketplace_slug(slug)
            .ok_or_else(|| anyhow::anyhow!("marketplace registry module slug is invalid"))?;
        validate_cache_key_component("slug", &slug)?;

        let _permit =
            try_acquire_fetch_permit(Arc::clone(&self.fetch_permits), &self.saturated_fetches)?;
        let result = fetch_module_from_path(
            &self.client,
            &self.registry_id,
            registry_url,
            &slug,
            locale,
            self.read_budget.max_response_bytes,
        )
        .await;
        self.record_fetch(result)
    }

    #[cfg(test)]
    fn saturated_fetches(&self) -> u64 {
        self.saturated_fetches.load(AtomicOrdering::Relaxed)
    }
}

#[async_trait]
impl MarketplaceCatalogProvider for HardenedRegistryMarketplaceProvider {
    fn provider_key(&self) -> &str {
        &self.registry_id
    }

    fn health_snapshot(&self) -> MarketplaceProviderHealthSnapshot {
        self.provider_health()
    }

    async fn list_modules(
        &self,
        _manifest: &ModulesManifest,
        _registry: &ModuleRegistry,
        query: &MarketplaceCatalogQuery,
    ) -> anyhow::Result<Vec<CatalogManifestModule>> {
        let Some(registry_url) = &self.registry_url else {
            return Ok(Vec::new());
        };

        match self.load_catalog(registry_url, query).await {
            Ok(catalog) => Ok(catalog.modules.as_ref().clone()),
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "Remote marketplace catalog unavailable for this request; falling back to local catalog"
                );
                Ok(Vec::new())
            }
        }
    }

    async fn get_module(
        &self,
        _manifest: &ModulesManifest,
        _registry: &ModuleRegistry,
        query: &MarketplaceCatalogQuery,
        slug: &str,
    ) -> anyhow::Result<Option<CatalogManifestModule>> {
        let Some(registry_url) = &self.registry_url else {
            return Ok(None);
        };

        match self
            .fetch_module(registry_url, slug, &query.registry_locale)
            .await
        {
            Ok(module) => Ok(module),
            Err(error) => {
                tracing::error!(
                    error = %error,
                    "Bounded marketplace registry detail fetch failed closed"
                );
                Err(error)
            }
        }
    }
}

fn parse_marketplace_registry_configs(encoded: &str) -> anyhow::Result<Vec<(String, String)>> {
    let configs: Vec<MarketplaceRegistryConfig> = serde_json::from_str(encoded)?;
    if configs.is_empty() {
        anyhow::bail!("configuration must contain at least one registry");
    }
    let mut registry_ids = std::collections::BTreeSet::new();
    configs
        .into_iter()
        .map(|config| {
            let registry_id = normalize_module_registry_id(&config.id)
                .filter(|normalized| normalized == &config.id)
                .ok_or_else(|| anyhow::anyhow!("registry id must be canonical"))?;
            if !registry_ids.insert(registry_id.clone()) {
                anyhow::bail!("duplicate registry id `{registry_id}`");
            }
            let registry_url = normalize_production_registry_url(&config.url)
                .map_err(|error| anyhow::anyhow!("invalid URL for `{registry_id}`: {error}"))?;
            Ok((registry_id, registry_url))
        })
        .collect()
}

fn normalize_production_registry_url(value: &str) -> anyhow::Result<String> {
    let value = value.trim();
    if value.is_empty() {
        anyhow::bail!("URL must not be empty");
    }
    let mut url = Url::parse(value)?;
    if url.scheme() != "https" {
        anyhow::bail!("URL must use HTTPS");
    }
    if !url.username().is_empty() || url.password().is_some() {
        anyhow::bail!("URL must not contain credentials");
    }
    if url.query().is_some() || url.fragment().is_some() {
        anyhow::bail!("URL must not contain a query or fragment");
    }
    let normalized_path = url.path().trim_end_matches('/').to_string();
    url.set_path(&normalized_path);
    Ok(url.to_string().trim_end_matches('/').to_string())
}

async fn fetch_catalog(
    client: &Client,
    registry_id: &str,
    registry_url: &str,
    query: &MarketplaceCatalogQuery,
    max_response_bytes: usize,
) -> anyhow::Result<Arc<CachedRegistryCatalog>> {
    let mut modules = Vec::new();
    let mut slugs = HashSet::new();
    let mut encoded_bytes = 0;
    let mut expected_total = None;

    for page_index in 0..MAX_REGISTRY_CATALOG_PAGES {
        let page = fetch_catalog_page(
            client,
            registry_url,
            query,
            (page_index > 0).then_some(modules.len()),
            max_response_bytes - encoded_bytes,
        )
        .await?;
        validate_registry_schema_version(page.payload.schema_version)?;
        encoded_bytes += page.encoded_bytes;
        if page_index == 0 {
            expected_total = page.total_count;
        }
        if let Some(total) = expected_total {
            anyhow::ensure!(
                page.total_count == Some(total),
                "marketplace registry catalog total changed while paging"
            );
            let page_len = page.payload.modules.len();
            anyhow::ensure!(
                page_len <= total.saturating_sub(modules.len())
                    && (page_len > 0 || modules.len() == total),
                "marketplace registry catalog page does not match the advertised total"
            );
        }
        // Legacy registries without X-Total-Count return a single payload,
        // but are subject to the same identity checks as every paged result.
        for module in page.payload.modules {
            anyhow::ensure!(
                slugs.insert(module.slug.clone()),
                "marketplace registry catalog repeated a module while paging"
            );
            modules.push(registry_module_into_catalog(module, registry_id)?);
        }
        if expected_total.is_none_or(|total| modules.len() == total) {
            return Ok(Arc::new(CachedRegistryCatalog::new(modules, encoded_bytes)));
        }
        anyhow::ensure!(
            encoded_bytes < max_response_bytes,
            "marketplace registry catalog exhausted its response byte budget while paging"
        );
    }

    anyhow::bail!("marketplace registry catalog exceeds {MAX_REGISTRY_CATALOG_PAGES} pages")
}

struct RegistryCatalogPage {
    payload: RegistryCatalogResponse,
    encoded_bytes: usize,
    total_count: Option<usize>,
}

async fn fetch_catalog_page(
    client: &Client,
    registry_url: &str,
    query: &MarketplaceCatalogQuery,
    offset: Option<usize>,
    max_response_bytes: usize,
) -> anyhow::Result<RegistryCatalogPage> {
    let endpoint = format!(
        "{}{}",
        registry_url.trim_end_matches('/'),
        registry_catalog_path()
    );
    let mut request = with_registry_locale(client.get(endpoint), &query.registry_locale);
    if let Some(search) = normalized(&query.search) {
        request = request.query(&[("search", search)]);
    }
    if let Some(category) = normalized(&query.category) {
        request = request.query(&[("category", category)]);
    }
    if let Some(tag) = normalized(&query.tag) {
        request = request.query(&[("tag", tag)]);
    }
    if let Some(offset) = offset {
        request = request.query(&[("limit", REGISTRY_CATALOG_PAGE_SIZE), ("offset", offset)]);
    }
    let response = require_registry_ok(request.send().await?)?;
    let mut totals = response
        .headers()
        .get_all(REGISTRY_CATALOG_TOTAL_COUNT_HEADER)
        .iter();
    let total_count = totals
        .next()
        .map(|value| Ok::<_, anyhow::Error>(value.to_str()?.trim().parse::<usize>()?))
        .transpose()?;
    anyhow::ensure!(
        totals.next().is_none(),
        "marketplace registry catalog sent multiple total counts"
    );
    let bytes = read_bounded_response(response, max_response_bytes).await?;
    let payload = serde_json::from_slice::<RegistryCatalogResponse>(&bytes)?;
    Ok(RegistryCatalogPage {
        payload,
        encoded_bytes: bytes.len(),
        total_count,
    })
}

async fn fetch_module_from_path(
    client: &Client,
    registry_id: &str,
    registry_url: &str,
    slug: &str,
    locale: &MarketplaceRegistryLocale,
    max_response_bytes: usize,
) -> anyhow::Result<Option<CatalogManifestModule>> {
    let endpoint = format!(
        "{}{}",
        registry_url.trim_end_matches('/'),
        registry_catalog_module_path().replace("{slug}", slug)
    );
    let response = with_registry_locale(client.get(endpoint), locale)
        .send()
        .await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let response = require_registry_ok(response)?;
    let bytes = read_bounded_response(response, max_response_bytes).await?;
    let module = serde_json::from_slice::<RegistryCatalogModule>(&bytes)?;
    anyhow::ensure!(
        module.slug == slug,
        "marketplace registry detail did not match the requested module slug"
    );
    Ok(Some(registry_module_into_catalog(module, registry_id)?))
}

fn require_registry_ok(response: Response) -> anyhow::Result<Response> {
    // reqwest's error_for_status accepts 3xx responses. The catalog contract
    // has no redirect, partial representation or conditional response here.
    anyhow::ensure!(
        response.status() == reqwest::StatusCode::OK,
        "unexpected marketplace registry HTTP status: {}",
        response.status()
    );
    Ok(response)
}

fn with_registry_locale(
    request: RequestBuilder,
    locale: &MarketplaceRegistryLocale,
) -> RequestBuilder {
    match locale.accept_language() {
        Some(value) => request.header(ACCEPT_LANGUAGE, value),
        None => request,
    }
}

async fn read_bounded_response(response: Response, maximum: usize) -> anyhow::Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > maximum as u64)
    {
        anyhow::bail!("marketplace registry response exceeds {maximum} bytes");
    }

    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        let next_len = bytes
            .len()
            .checked_add(chunk.len())
            .ok_or_else(|| anyhow::anyhow!("marketplace registry response length overflow"))?;
        if next_len > maximum {
            anyhow::bail!("marketplace registry response exceeds {maximum} bytes");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn try_acquire_fetch_permit(
    permits: Arc<Semaphore>,
    saturated_fetches: &AtomicU64,
) -> anyhow::Result<OwnedSemaphorePermit> {
    permits.try_acquire_owned().map_err(|_| {
        saturated_fetches.fetch_add(1, AtomicOrdering::Relaxed);
        anyhow::anyhow!("marketplace registry fetch capacity is saturated")
    })
}

fn registry_catalog_cache_key(
    registry_id: &str,
    registry_url: &str,
    query: &MarketplaceCatalogQuery,
) -> anyhow::Result<String> {
    let registry_url = registry_url.trim().trim_end_matches('/');
    let search = normalized(&query.search).unwrap_or_default();
    let category = normalized(&query.category).unwrap_or_default();
    let tag = normalized(&query.tag).unwrap_or_default();
    let locale = query.registry_locale.accept_language().unwrap_or_default();
    for (name, value) in [
        ("registry_id", registry_id),
        ("registry_url", registry_url),
        ("search", search),
        ("category", category),
        ("tag", tag),
        ("accept_language", locale),
    ] {
        validate_cache_key_component(name, value)?;
    }

    let mut digest = Sha256::new();
    digest.update(REGISTRY_CACHE_KEY_PREFIX.as_bytes());
    for value in [registry_id, registry_url, search, category, tag, locale] {
        digest.update((value.len() as u64).to_be_bytes());
        digest.update(value.as_bytes());
    }
    Ok(format!(
        "{REGISTRY_CACHE_KEY_PREFIX}:{}",
        hex::encode(digest.finalize())
    ))
}

fn validate_cache_key_component(name: &str, value: &str) -> anyhow::Result<()> {
    if value.len() > MAX_REGISTRY_CACHE_KEY_COMPONENT_BYTES {
        anyhow::bail!(
            "marketplace registry {name} is {} bytes; maximum is {}",
            value.len(),
            MAX_REGISTRY_CACHE_KEY_COMPONENT_BYTES
        );
    }
    Ok(())
}

fn normalized(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn positive_env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn positive_env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn validate_registry_fetch_capacity(capacity: usize) -> Result<usize, Error> {
    // Tokio panics rather than returning an error above MAX_PERMITS.
    if capacity == 0 || capacity > Semaphore::MAX_PERMITS {
        return Err(Error::Message(
            "RUSTOK_MARKETPLACE_REGISTRY_MAX_CONCURRENT_FETCHES exceeds the supported range"
                .to_string(),
        ));
    }
    Ok(capacity)
}

fn validate_registry_schema_version(schema_version: u32) -> anyhow::Result<()> {
    if schema_version == REGISTRY_CATALOG_SCHEMA_VERSION {
        Ok(())
    } else {
        anyhow::bail!(
            "Unsupported registry catalog schema_version={schema_version}; expected {}",
            REGISTRY_CATALOG_SCHEMA_VERSION
        )
    }
}

fn registry_module_into_catalog(
    module: RegistryCatalogModule,
    registry_id: &str,
) -> anyhow::Result<CatalogManifestModule> {
    validate_registry_module(&module, registry_id)?;
    let versions = normalize_registry_versions(
        module
            .versions
            .into_iter()
            .map(RegistryCatalogVersion::into_catalog_version)
            .collect::<anyhow::Result<Vec<_>>>()?,
    );
    Ok(CatalogManifestModule {
        slug: module.slug,
        source: module.source,
        crate_name: module.crate_name,
        name: module.name,
        category: module.category,
        tags: module.tags,
        icon_url: module.icon_url,
        banner_url: module.banner_url,
        screenshots: module.screenshots,
        version: module.version,
        description: module.description,
        git: module.git,
        rev: module.rev,
        path: module.path,
        required: module.required,
        depends_on: module.depends_on,
        ownership: module.ownership,
        trust_level: module.trust_level,
        rustok_min_version: module.rustok_min_version,
        rustok_max_version: module.rustok_max_version,
        publisher: normalize_optional_publisher(module.publisher),
        checksum_sha256: normalize_optional_checksum(module.checksum_sha256),
        signature: module.signature,
        versions,
        has_admin_ui: false,
        has_storefront_ui: false,
        ui_classification: "no-ui".to_string(),
        recommended_admin_surfaces: module.recommended_admin_surfaces,
        showcase_admin_surfaces: module.showcase_admin_surfaces,
        settings_schema: module.settings_schema,
    })
}

fn validate_registry_module(
    module: &RegistryCatalogModule,
    registry_id: &str,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        normalize_module_marketplace_slug(&module.slug).as_deref() == Some(module.slug.as_str()),
        "marketplace registry returned a noncanonical module slug"
    );
    let mut versions = HashSet::new();
    for version in &module.versions {
        anyhow::ensure!(
            !version.version.is_empty() && version.version.trim() == version.version,
            "marketplace registry returned an invalid release version identity"
        );
        anyhow::ensure!(
            versions.insert(version.version.as_str()),
            "marketplace registry returned duplicate release version identities"
        );
    }

    if module.ownership == "third_party" && !module.versions.iter().any(|version| !version.yanked) {
        anyhow::bail!("third-party registry module requires at least one active artifact release");
    }
    for version in &module.versions {
        let Some(artifact) = &version.artifact else {
            if module.ownership == "third_party" && !version.yanked {
                anyhow::bail!(
                    "active third-party registry release is missing immutable artifact identity"
                );
            }
            continue;
        };
        let artifact = artifact.clone().into_owner()?;
        if artifact.registry_id != registry_id {
            anyhow::bail!(
                "registry release identity does not match the configured registry provider"
            );
        }
    }
    Ok(())
}

fn normalize_optional_publisher(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn normalize_optional_checksum(value: Option<String>) -> Option<String> {
    let value = value?.trim().to_ascii_lowercase();
    (value.len() == 64 && value.chars().all(|ch| ch.is_ascii_hexdigit())).then_some(value)
}

fn normalize_optional_published_at(value: Option<String>) -> Option<String> {
    let value = value?.trim().to_string();
    if value.is_empty() {
        return None;
    }
    DateTime::parse_from_rfc3339(&value).ok().map(|value| {
        value
            .with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::Secs, true)
    })
}

fn normalize_registry_versions(
    mut versions: Vec<CatalogModuleVersion>,
) -> Vec<CatalogModuleVersion> {
    for version in &mut versions {
        version.published_at = normalize_optional_published_at(version.published_at.take());
        version.checksum_sha256 = normalize_optional_checksum(version.checksum_sha256.take());
    }
    versions.sort_by(compare_registry_versions);
    versions
}

fn compare_registry_versions(
    left: &CatalogModuleVersion,
    right: &CatalogModuleVersion,
) -> Ordering {
    left.yanked
        .cmp(&right.yanked)
        .then_with(|| compare_registry_semver_desc(&left.version, &right.version))
        .then_with(|| right.published_at.cmp(&left.published_at))
        .then_with(|| right.version.cmp(&left.version))
}

fn compare_registry_semver_desc(left: &str, right: &str) -> Ordering {
    match (Version::parse(left), Version::parse(right)) {
        (Ok(left), Ok(right)) => right.cmp(&left),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::marketplace_catalog::{
        RegistryCatalogArtifactRelease, RegistryCatalogEvidenceReference,
    };
    use axum::routing::get;
    use axum::{Json, Router};
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use tokio::net::TcpListener;
    use tokio::sync::{Notify, oneshot};

    fn test_client() -> Client {
        Client::builder()
            .no_proxy()
            .build()
            .expect("test client should build")
    }

    #[test]
    fn production_registry_url_requires_https_without_embedded_authority() {
        assert_eq!(
            normalize_production_registry_url("https://registry.example.test/api/").unwrap(),
            "https://registry.example.test/api"
        );
        assert!(normalize_production_registry_url("http://registry.example.test").is_err());
        assert!(normalize_production_registry_url("https://user@registry.example.test").is_err());
        assert!(
            normalize_production_registry_url("https://registry.example.test?tenant=one").is_err()
        );
    }

    #[test]
    fn federated_registry_configuration_requires_unique_canonical_identities() {
        let configs = parse_marketplace_registry_configs(
            r#"[
                {"id":"community.eu","url":"https://registry.example/eu"},
                {"id":"partners","url":"https://partners.example/modules"}
            ]"#,
        )
        .expect("federated registry configuration");
        assert_eq!(configs.len(), 2);
        assert_eq!(configs[0].0, "community.eu");
        assert!(
            parse_marketplace_registry_configs(
                r#"[{"id":"Community","url":"https://registry.example"}]"#
            )
            .is_err()
        );
        assert!(
            parse_marketplace_registry_configs(
                r#"[
                    {"id":"community","url":"https://one.example"},
                    {"id":"community","url":"https://two.example"}
                ]"#
            )
            .is_err()
        );
        assert!(
            parse_marketplace_registry_configs(
                r#"[{"id":"community","url":"http://registry.example"}]"#
            )
            .is_err()
        );
    }

    #[test]
    fn registry_identity_is_stable_and_bounded() {
        assert_eq!(
            normalize_module_registry_id(" Community.EU ").as_deref(),
            Some("community.eu")
        );
        assert!(normalize_module_registry_id("community/eu").is_none());
        assert!(normalize_module_registry_id("-community").is_none());
        assert!(normalize_module_registry_id(&"x".repeat(97)).is_none());
    }

    fn registry_evidence(kind: &str, marker: char) -> RegistryCatalogEvidenceReference {
        RegistryCatalogEvidenceReference {
            kind: kind.to_string(),
            reference: format!("oci://registry.example/evidence/{kind}"),
            digest: format!("sha256:{}", marker.to_string().repeat(64)),
        }
    }

    fn registry_artifact(registry_id: &str) -> RegistryCatalogArtifactRelease {
        RegistryCatalogArtifactRelease {
            registry_id: registry_id.to_string(),
            repository: "modules/sample".to_string(),
            origin: "external_prebuilt".to_string(),
            runtime_kind: "wasm_component".to_string(),
            oci_manifest_digest: format!("sha256:{}", "a".repeat(64)),
            payload_digest: format!("sha256:{}", "b".repeat(64)),
            descriptor_digest: format!("sha256:{}", "c".repeat(64)),
            source_reference: "https://source.example/sample/revision/exact".to_string(),
            source_digest: format!("sha256:{}", "d".repeat(64)),
            evidence: vec![
                registry_evidence("author_signature", 'e'),
                registry_evidence("sbom", 'f'),
                registry_evidence("provenance", '1'),
                registry_evidence("platform_admission", '2'),
                registry_evidence("marketplace_approval", '3'),
            ],
        }
    }

    fn third_party_registry_module(
        artifact: Option<RegistryCatalogArtifactRelease>,
    ) -> RegistryCatalogModule {
        RegistryCatalogModule {
            slug: "sample".to_string(),
            source: "registry".to_string(),
            crate_name: "sample".to_string(),
            name: Some("Sample".to_string()),
            category: None,
            tags: Vec::new(),
            icon_url: None,
            banner_url: None,
            screenshots: Vec::new(),
            version: Some("1.0.0".to_string()),
            description: Some("Sample module".to_string()),
            content_format: "plain_text".to_string(),
            content_trust: "registry_reviewed".to_string(),
            git: None,
            rev: None,
            path: None,
            required: false,
            depends_on: Vec::new(),
            ownership: "third_party".to_string(),
            trust_level: "verified".to_string(),
            rustok_min_version: None,
            rustok_max_version: None,
            publisher: Some("sample-publisher".to_string()),
            checksum_sha256: None,
            signature: None,
            versions: vec![RegistryCatalogVersion {
                version: "1.0.0".to_string(),
                changelog: None,
                yanked: false,
                published_at: Some("2026-07-26T00:00:00Z".to_string()),
                checksum_sha256: None,
                signature: None,
                artifact,
            }],
            recommended_admin_surfaces: Vec::new(),
            showcase_admin_surfaces: Vec::new(),
            settings_schema: Default::default(),
        }
    }

    #[test]
    fn third_party_release_requires_matching_immutable_registry_identity() {
        let accepted = registry_module_into_catalog(
            third_party_registry_module(Some(registry_artifact("community.eu"))),
            "community.eu",
        )
        .expect("matching immutable artifact release");
        assert_eq!(
            accepted.versions[0]
                .artifact
                .as_ref()
                .map(|artifact| artifact.registry_id.as_str()),
            Some("community.eu")
        );

        let missing =
            registry_module_into_catalog(third_party_registry_module(None), "community.eu")
                .expect_err("active third-party release must have immutable artifact identity");
        assert!(
            missing
                .to_string()
                .contains("missing immutable artifact identity")
        );

        let mismatch = registry_module_into_catalog(
            third_party_registry_module(Some(registry_artifact("different.registry"))),
            "community.eu",
        )
        .expect_err("artifact identity must belong to the configured registry");
        assert!(mismatch.to_string().contains("does not match"));
    }

    #[test]
    fn registry_capacity_rejects_values_that_would_panic_tokio() {
        assert!(validate_registry_fetch_capacity(0).is_err());
        assert_eq!(validate_registry_fetch_capacity(16).unwrap(), 16);
        assert!(validate_registry_fetch_capacity(Semaphore::MAX_PERMITS + 1).is_err());
    }

    #[test]
    fn remote_module_rejects_noncanonical_slug_and_ambiguous_release_identity() {
        let mut module = catalog_paging_payload(&["Alpha"]).modules.remove(0);
        assert!(registry_module_into_catalog(module.clone(), "registry").is_err());
        module.slug = "alpha".to_owned();
        let mut conflicting = module.versions[0].clone();
        conflicting.yanked = true;
        module.versions.push(conflicting);
        assert!(
            registry_module_into_catalog(module, "registry")
                .unwrap_err()
                .to_string()
                .contains("duplicate release version identities")
        );
    }

    #[test]
    fn provider_health_distinguishes_disabled_ready_and_degraded() {
        let disabled = HardenedRegistryMarketplaceProvider::new(
            None,
            test_client(),
            Duration::from_secs(60),
            1024,
            1024,
            1,
        );
        assert_eq!(
            disabled.provider_health().status,
            MarketplaceProviderHealthStatus::Disabled
        );

        let provider = HardenedRegistryMarketplaceProvider::new(
            Some("https://registry.example.test".to_string()),
            test_client(),
            Duration::from_secs(60),
            1024,
            1024,
            1,
        );
        assert_eq!(
            provider.provider_health().status,
            MarketplaceProviderHealthStatus::Unknown
        );
        provider.mark_failure();
        assert_eq!(
            provider.provider_health().status,
            MarketplaceProviderHealthStatus::Degraded
        );
        assert_eq!(provider.provider_health().consecutive_failures, 1);
        provider.mark_success();
        assert_eq!(
            provider.provider_health().status,
            MarketplaceProviderHealthStatus::Ready
        );
        assert_eq!(provider.provider_health().consecutive_failures, 0);
        assert!(provider.provider_health().last_success_unix_ms.is_some());
    }

    #[tokio::test]
    async fn registry_non_ok_responses_cannot_become_successful_catalogs() {
        use axum::http::StatusCode;

        let app = Router::new()
            .route(
                registry_catalog_path(),
                get(|| async {
                    (StatusCode::FOUND, Json(catalog_paging_payload(&["alpha"])))
                }),
            )
            .route(
                registry_catalog_module_path(),
                get(|| async {
                    (
                        StatusCode::PARTIAL_CONTENT,
                        Json(catalog_paging_payload(&["alpha"]).modules.remove(0)),
                    )
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let provider = HardenedRegistryMarketplaceProvider::new(
            Some(base.clone()),
            client,
            Duration::from_secs(60),
            1024 * 1024,
            64 * 1024,
            1,
        );

        let query = MarketplaceCatalogQuery::default();
        assert!(provider.load_catalog(&base, &query).await.is_err());
        assert!(
            provider
                .fetch_module(&base, "alpha", &query.registry_locale)
                .await
                .is_err()
        );
        assert_eq!(
            provider.provider_health().status,
            MarketplaceProviderHealthStatus::Degraded
        );
        assert_eq!(provider.provider_health().consecutive_failures, 2);
        server.abort();
    }

    #[tokio::test]
    async fn module_not_found_is_distinct_from_registry_failure() {
        let app = Router::new().route(
            registry_catalog_module_path(),
            get(|| async { axum::http::StatusCode::NOT_FOUND }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = HardenedRegistryMarketplaceProvider::new(
            Some(format!("http://{address}")),
            test_client(),
            Duration::from_secs(60),
            1024,
            1024,
            1,
        );

        let module = provider
            .fetch_module(
                provider.registry_url.as_deref().unwrap(),
                "missing-module",
                &MarketplaceRegistryLocale::default(),
            )
            .await
            .expect("404 is a valid not-found response");

        assert!(module.is_none());
        server.abort();
    }

    fn query(search: &str, category: &str, tag: &str) -> MarketplaceCatalogQuery {
        MarketplaceCatalogQuery {
            search: Some(search.to_string()),
            category: Some(category.to_string()),
            tag: Some(tag.to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn cache_key_is_bounded_hashed_and_length_delimited() {
        let registry_url = "https://registry.example.test/private/path";
        let first = registry_catalog_cache_key(
            "community.eu",
            registry_url,
            &query("a|category=b", "c", "d"),
        )
        .unwrap();
        let second = registry_catalog_cache_key(
            "community.eu",
            registry_url,
            &query("a", "b|category=c", "d"),
        )
        .unwrap();

        assert_ne!(first, second);
        assert!(first.starts_with("registry-catalog:"));
        assert_eq!(first.len(), REGISTRY_CACHE_KEY_PREFIX.len() + 1 + 64);
        assert!(!first.contains("registry.example"));
        assert!(!first.contains("category"));
    }

    #[test]
    fn oversized_cache_key_component_is_rejected_before_hashing() {
        let error = registry_catalog_cache_key(
            "community.eu",
            "https://registry.example.test",
            &MarketplaceCatalogQuery {
                search: Some("x".repeat(MAX_REGISTRY_CACHE_KEY_COMPONENT_BYTES + 1)),
                ..MarketplaceCatalogQuery::default()
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("maximum"));
    }

    #[test]
    fn cache_weight_tracks_payload_bytes() {
        let small = Arc::new(CachedRegistryCatalog::new(Vec::new(), 32));
        let large = Arc::new(CachedRegistryCatalog::new(Vec::new(), 4_096));
        let key = "key".to_string();
        assert!(
            cached_registry_catalog_weight(&key, &large)
                > cached_registry_catalog_weight(&key, &small)
        );
    }

    fn catalog_paging_payload(slugs: &[&str]) -> RegistryCatalogResponse {
        RegistryCatalogResponse {
            schema_version: REGISTRY_CATALOG_SCHEMA_VERSION,
            modules: slugs
                .iter()
                .map(|slug| {
                    let mut module = third_party_registry_module(None);
                    module.ownership = "first_party".into();
                    module.slug = (*slug).into();
                    module
                })
                .collect(),
        }
    }

    #[tokio::test]
    async fn catalog_paging_fetches_all_pages_with_filters_and_caches_complete_result() {
        use axum::extract::Query;
        use std::collections::HashMap;

        let calls = Arc::new(AtomicUsize::new(0));
        let handler_calls = calls.clone();
        let app = Router::new().route(
            registry_catalog_path(),
            get(move |Query(params): Query<HashMap<String, String>>| {
                let calls = handler_calls.clone();
                async move {
                    assert_eq!(params["search"], "sample");
                    assert_eq!(params["category"], "tools");
                    assert_eq!(params["tag"], "demo");
                    let payload = match calls.fetch_add(1, AtomicOrdering::SeqCst) {
                        0 => {
                            assert!(!params.contains_key("offset"));
                            catalog_paging_payload(&["alpha", "beta"])
                        }
                        1 => {
                            assert_eq!(params["offset"], "2");
                            assert_eq!(params["limit"], "100");
                            catalog_paging_payload(&["gamma"])
                        }
                        _ => panic!("cached catalog should not refetch either page"),
                    };
                    ([(REGISTRY_CATALOG_TOTAL_COUNT_HEADER, "3")], Json(payload))
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = HardenedRegistryMarketplaceProvider::new(
            Some(base.clone()),
            test_client(),
            Duration::from_secs(60),
            1024 * 1024,
            64 * 1024,
            1,
        );
        let filter = query("sample", "tools", "demo");
        let catalog = provider.load_catalog(&base, &filter).await.unwrap();
        assert_eq!(
            catalog
                .modules
                .iter()
                .map(|module| module.slug.as_str())
                .collect::<Vec<_>>(),
            ["alpha", "beta", "gamma"]
        );
        let expected_weight = serde_json::to_vec(&catalog_paging_payload(&["alpha", "beta"]))
            .unwrap()
            .len()
            + serde_json::to_vec(&catalog_paging_payload(&["gamma"]))
                .unwrap()
                .len();
        assert_eq!(catalog.encoded_bytes, expected_weight);
        let cached = provider.load_catalog(&base, &filter).await.unwrap();
        assert!(Arc::ptr_eq(&cached, &catalog));
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 2);
        server.abort();
    }

    #[tokio::test]
    async fn catalog_paging_and_detail_cache_keep_registry_languages_separate() {
        use axum::extract::{Path, Query};
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::IntoResponse;
        use std::collections::HashMap;

        fn language(headers: &HeaderMap) -> &'static str {
            match headers
                .get(ACCEPT_LANGUAGE)
                .and_then(|value| value.to_str().ok())
            {
                Some("en") => "english",
                Some("ru-RU, en;q=0.9") => "russian",
                other => panic!("unexpected outbound language: {other:?}"),
            }
        }

        let list_calls = Arc::new(AtomicUsize::new(0));
        let detail_calls = Arc::new(AtomicUsize::new(0));
        let list_handler = list_calls.clone();
        let detail_handler = detail_calls.clone();
        let app = Router::new()
            .route(
                registry_catalog_path(),
                get(
                    move |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| {
                        let calls = list_handler.clone();
                        async move {
                            calls.fetch_add(1, AtomicOrdering::SeqCst);
                            assert_eq!(params["search"], "sample");
                            let slug = if params.contains_key("offset") {
                                "beta"
                            } else {
                                "alpha"
                            };
                            let mut payload = catalog_paging_payload(&[slug]);
                            payload.modules[0].name =
                                Some(format!("{}-{slug}", language(&headers)));
                            ([(REGISTRY_CATALOG_TOTAL_COUNT_HEADER, "2")], Json(payload))
                        }
                    },
                ),
            )
            .route(
                registry_catalog_module_path(),
                get(move |headers: HeaderMap, Path(slug): Path<String>| {
                    let calls = detail_handler.clone();
                    async move {
                        calls.fetch_add(1, AtomicOrdering::SeqCst);
                        let language = language(&headers);
                        if slug == "locale_only" && language == "english" {
                            return StatusCode::NOT_FOUND.into_response();
                        }
                        let mut module = catalog_paging_payload(&[&slug]).modules.remove(0);
                        module.name = Some(format!("{language}-{slug}"));
                        Json(module).into_response()
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let ttl = Duration::from_secs(60);
        let provider = super::super::HardenedRegistryMarketplaceProvider::with_inner(
            HardenedRegistryMarketplaceProvider::new(
                Some(base),
                test_client(),
                ttl,
                1024 * 1024,
                64 * 1024,
                1,
            ),
            ttl,
            ttl,
            1024 * 1024,
        );
        let manifest = ModulesManifest::default();
        let registry = ModuleRegistry::new();

        for (preferred, fallback, expected) in [
            ("en", "EN", "english"),
            ("ru-RU", "en", "russian"),
            ("RU_ru", "EN", "russian"),
            ("EN", "en", "english"),
        ] {
            let query = MarketplaceCatalogQuery {
                registry_locale: MarketplaceRegistryLocale::new(Some(preferred), Some(fallback)),
                ..query("sample", "", "")
            };
            let modules = provider
                .list_modules(&manifest, &registry, &query)
                .await
                .unwrap();
            assert_eq!(
                modules
                    .into_iter()
                    .map(|module| module.name.unwrap())
                    .collect::<Vec<_>>(),
                [format!("{expected}-alpha"), format!("{expected}-beta")]
            );
            let detail = provider
                .get_module(&manifest, &registry, &query, "alpha")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                detail.name.as_deref(),
                Some(format!("{expected}-alpha").as_str())
            );
            let localized = provider
                .get_module(&manifest, &registry, &query, "locale_only")
                .await
                .unwrap();
            assert_eq!(localized.is_some(), expected == "russian");
        }
        assert_eq!(list_calls.load(AtomicOrdering::SeqCst), 4);
        assert_eq!(detail_calls.load(AtomicOrdering::SeqCst), 4);
        server.abort();
    }

    #[tokio::test]
    async fn catalog_paging_rejects_mismatched_detail_without_caching_it() {
        use axum::extract::Path;

        let calls = Arc::new(AtomicUsize::new(0));
        let handler_calls = calls.clone();
        let app = Router::new().route(
            registry_catalog_module_path(),
            get(move |Path(slug): Path<String>| {
                let calls = handler_calls.clone();
                async move {
                    assert_eq!(slug, "alpha");
                    let response_slug = match calls.fetch_add(1, AtomicOrdering::SeqCst) {
                        0 => "unrelated",
                        1 => "alpha",
                        _ => panic!("a valid detail should be cached"),
                    };
                    Json(catalog_paging_payload(&[response_slug]).modules.remove(0))
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let ttl = Duration::from_secs(60);
        let provider = super::super::HardenedRegistryMarketplaceProvider::with_inner(
            HardenedRegistryMarketplaceProvider::new(
                Some(base),
                test_client(),
                ttl,
                1024 * 1024,
                64 * 1024,
                1,
            ),
            ttl,
            ttl,
            1024 * 1024,
        );
        let (manifest, registry, query) = (
            ModulesManifest::default(),
            ModuleRegistry::new(),
            MarketplaceCatalogQuery::default(),
        );

        let error = provider
            .get_module(&manifest, &registry, &query, "alpha")
            .await
            .expect_err("another module's card is a failed response, not a miss");
        assert!(
            error
                .to_string()
                .contains("did not match the requested module slug"),
            "{error}"
        );
        assert_eq!(
            provider.health_snapshot().status,
            MarketplaceProviderHealthStatus::Degraded
        );
        for _ in 0..2 {
            let module = provider
                .get_module(&manifest, &registry, &query, "alpha")
                .await
                .unwrap()
                .expect("valid detail");
            assert_eq!(module.slug, "alpha");
        }
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 2);
        assert_eq!(
            provider.health_snapshot().status,
            MarketplaceProviderHealthStatus::Ready
        );
        server.abort();
    }

    #[tokio::test]
    async fn legacy_catalog_duplicate_slugs_degrade_health_without_caching() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_calls = calls.clone();
        let app = Router::new().route(
            registry_catalog_path(),
            get(move || {
                let calls = handler_calls.clone();
                async move {
                    let slugs = if calls.fetch_add(1, AtomicOrdering::SeqCst) == 0 {
                        ["alpha", "alpha"]
                    } else {
                        ["alpha", "beta"]
                    };
                    // Legacy catalog without a pagination count header.
                    Json(catalog_paging_payload(&slugs))
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = HardenedRegistryMarketplaceProvider::new(
            Some(base.clone()),
            test_client(),
            Duration::from_secs(60),
            1024 * 1024,
            64 * 1024,
            1,
        );
        let filter = MarketplaceCatalogQuery::default();
        let error = provider.load_catalog(&base, &filter).await.err().unwrap();
        assert!(error.to_string().contains("repeated a module"));
        assert_eq!(
            provider.provider_health().status,
            MarketplaceProviderHealthStatus::Degraded
        );
        let recovered = provider.load_catalog(&base, &filter).await.unwrap();
        assert_eq!(recovered.modules.len(), 2);
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 2);
        assert_eq!(
            provider.provider_health().status,
            MarketplaceProviderHealthStatus::Ready
        );
        server.abort();
    }

    #[tokio::test]
    async fn catalog_paging_rejects_repeated_pages_without_caching_a_partial_list() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_calls = calls.clone();
        let app = Router::new().route(
            registry_catalog_path(),
            get(move || {
                let calls = handler_calls.clone();
                async move {
                    let slug = match calls.fetch_add(1, AtomicOrdering::SeqCst) {
                        3 => "beta",
                        _ => "alpha",
                    };
                    (
                        [(REGISTRY_CATALOG_TOTAL_COUNT_HEADER, "2")],
                        Json(catalog_paging_payload(&[slug])),
                    )
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = HardenedRegistryMarketplaceProvider::new(
            Some(base.clone()),
            test_client(),
            Duration::from_secs(60),
            1024 * 1024,
            64 * 1024,
            1,
        );
        let filter = MarketplaceCatalogQuery::default();
        let error = provider.load_catalog(&base, &filter).await.err().unwrap();
        assert!(error.to_string().contains("repeated a module"));
        let refreshed = provider.load_catalog(&base, &filter).await.unwrap();
        assert_eq!(refreshed.modules.len(), 2);
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 4);
        server.abort();
    }

    #[tokio::test]
    async fn catalog_paging_health_ignores_cache_hits_and_local_admission_failure() {
        use axum::extract::Query;
        use std::collections::HashMap;

        async fn list(
            provider: &HardenedRegistryMarketplaceProvider,
            filter: &MarketplaceCatalogQuery,
        ) -> Vec<CatalogManifestModule> {
            provider
                .list_modules(&ModulesManifest::default(), &ModuleRegistry::new(), filter)
                .await
                .unwrap()
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let handler_calls = calls.clone();
        let app = Router::new().route(
            registry_catalog_path(),
            get(move |Query(params): Query<HashMap<String, String>>| {
                let calls = handler_calls.clone();
                async move {
                    calls.fetch_add(1, AtomicOrdering::SeqCst);
                    let search = params["search"].as_str();
                    let continuation = params.contains_key("offset");
                    let slug = if continuation && search != "broken" {
                        "beta"
                    } else {
                        "alpha"
                    };
                    (
                        [(REGISTRY_CATALOG_TOTAL_COUNT_HEADER, "2")],
                        Json(catalog_paging_payload(&[slug])),
                    )
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = HardenedRegistryMarketplaceProvider::new(
            Some(base),
            test_client(),
            Duration::from_secs(60),
            1024 * 1024,
            64 * 1024,
            1,
        );
        let cached = query("cached", "", "");
        assert_eq!(list(&provider, &cached).await.len(), 2);
        let ready = provider.provider_health();
        assert_eq!(ready.status, MarketplaceProviderHealthStatus::Ready);
        assert!(ready.last_success_unix_ms.is_some());

        let oversized = query(
            &"x".repeat(MAX_REGISTRY_CACHE_KEY_COMPONENT_BYTES + 1),
            "",
            "",
        );
        assert!(list(&provider, &oversized).await.is_empty());
        let permit = provider.fetch_permits.clone().try_acquire_owned().unwrap();
        assert!(
            list(&provider, &query("saturated", "", ""))
                .await
                .is_empty()
        );
        assert_eq!(provider.saturated_fetches(), 1);
        assert_eq!(provider.provider_health(), ready);
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 2);
        drop(permit);

        assert!(list(&provider, &query("broken", "", "")).await.is_empty());
        let degraded = provider.provider_health();
        assert_eq!(degraded.status, MarketplaceProviderHealthStatus::Degraded);
        assert_eq!(degraded.consecutive_failures, 1);
        assert_eq!(degraded.last_success_unix_ms, ready.last_success_unix_ms);

        assert_eq!(list(&provider, &cached).await.len(), 2);
        assert_eq!(provider.provider_health(), degraded);
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 4);

        assert_eq!(list(&provider, &query("recovered", "", "")).await.len(), 2);
        let recovered = provider.provider_health();
        assert_eq!(recovered.status, MarketplaceProviderHealthStatus::Ready);
        assert_eq!(recovered.consecutive_failures, 0);
        assert!(recovered.last_success_unix_ms.is_some());
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 6);
        server.abort();
    }

    #[tokio::test]
    async fn catalog_paging_shares_one_byte_budget_across_pages() {
        use axum::extract::Query;
        use std::collections::HashMap;

        let app = Router::new().route(
            registry_catalog_path(),
            get(|Query(params): Query<HashMap<String, String>>| async move {
                let slug = if params.contains_key("offset") {
                    "beta"
                } else {
                    "alpha"
                };
                (
                    [(REGISTRY_CATALOG_TOTAL_COUNT_HEADER, "2")],
                    Json(catalog_paging_payload(&[slug])),
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let one_page = serde_json::to_vec(&catalog_paging_payload(&["alpha"]))
            .unwrap()
            .len();

        let error = fetch_catalog(
            &test_client(),
            "registry",
            &base,
            &MarketplaceCatalogQuery::default(),
            one_page + 1,
        )
        .await
        .err()
        .unwrap();
        assert!(error.to_string().contains("exceeds 1 bytes"));
        server.abort();
    }

    #[tokio::test]
    async fn concurrent_catalog_misses_are_single_flight() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_calls = Arc::clone(&calls);
        let app = Router::new().route(
            registry_catalog_path(),
            get(move || {
                let handler_calls = Arc::clone(&handler_calls);
                async move {
                    handler_calls.fetch_add(1, AtomicOrdering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    Json(RegistryCatalogResponse {
                        schema_version: REGISTRY_CATALOG_SCHEMA_VERSION,
                        modules: Vec::new(),
                    })
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let provider = Arc::new(HardenedRegistryMarketplaceProvider::new(
            Some(format!("http://{address}")),
            test_client(),
            Duration::from_secs(60),
            1024 * 1024,
            1024 * 1024,
            8,
        ));
        let first = {
            let provider = Arc::clone(&provider);
            tokio::spawn(async move {
                provider
                    .load_catalog(
                        provider.registry_url.as_deref().unwrap(),
                        &MarketplaceCatalogQuery::default(),
                    )
                    .await
                    .unwrap()
            })
        };
        let second = {
            let provider = Arc::clone(&provider);
            tokio::spawn(async move {
                provider
                    .load_catalog(
                        provider.registry_url.as_deref().unwrap(),
                        &MarketplaceCatalogQuery::default(),
                    )
                    .await
                    .unwrap()
            })
        };

        let (first, second) = tokio::join!(first, second);
        assert!(Arc::ptr_eq(&first.unwrap(), &second.unwrap()));
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 1);
        server.abort();
    }

    #[tokio::test]
    async fn distinct_catalog_misses_respect_the_global_fetch_budget() {
        let calls = Arc::new(AtomicUsize::new(0));
        let handler_calls = Arc::clone(&calls);
        let started = Arc::new(Notify::new());
        let handler_started = Arc::clone(&started);
        let (release_tx, release_rx) = oneshot::channel::<()>();
        let release = Arc::new(tokio::sync::Mutex::new(Some(release_rx)));
        let handler_release = Arc::clone(&release);
        let app = Router::new().route(
            registry_catalog_path(),
            get(move || {
                let handler_calls = Arc::clone(&handler_calls);
                let handler_started = Arc::clone(&handler_started);
                let handler_release = Arc::clone(&handler_release);
                async move {
                    handler_calls.fetch_add(1, AtomicOrdering::SeqCst);
                    handler_started.notify_one();
                    if let Some(release_rx) = handler_release.lock().await.take() {
                        drop(release_rx.await);
                    }
                    Json(RegistryCatalogResponse {
                        schema_version: REGISTRY_CATALOG_SCHEMA_VERSION,
                        modules: Vec::new(),
                    })
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = Arc::new(HardenedRegistryMarketplaceProvider::new(
            Some(format!("http://{address}")),
            test_client(),
            Duration::from_secs(60),
            1024 * 1024,
            1024 * 1024,
            1,
        ));

        let first = {
            let provider = Arc::clone(&provider);
            tokio::spawn(async move {
                provider
                    .load_catalog(
                        provider.registry_url.as_deref().unwrap(),
                        &query("first", "", ""),
                    )
                    .await
            })
        };
        tokio::time::timeout(Duration::from_secs(1), started.notified())
            .await
            .expect("first marketplace fetch did not start");

        let error = match provider
            .load_catalog(
                provider.registry_url.as_deref().unwrap(),
                &query("second", "", ""),
            )
            .await
        {
            Ok(_) => panic!("the saturated fetch should fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("capacity is saturated"));
        assert_eq!(provider.saturated_fetches(), 1);
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 1);

        release_tx
            .send(())
            .expect("release blocked marketplace fetch");
        first.await.unwrap().unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn chunked_oversized_response_is_rejected_before_json_parse() {
        let app = Router::new().route(registry_catalog_path(), get(|| async { "x".repeat(4_096) }));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let provider = HardenedRegistryMarketplaceProvider::new(
            Some(format!("http://{address}")),
            test_client(),
            Duration::from_secs(60),
            1024 * 1024,
            128,
            8,
        );

        let error = match provider
            .load_catalog(
                provider.registry_url.as_deref().unwrap(),
                &MarketplaceCatalogQuery::default(),
            )
            .await
        {
            Ok(_) => panic!("the oversized response should fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("exceeds 128 bytes"));
        server.abort();
    }
}
