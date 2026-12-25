mod bulk_read_model;
mod translation_target;
pub(crate) use translation_target::declare_translation_target_factory;

pub use translation_target::{
    SeoTranslationTargetProvider, register_seo_translation_target_provider,
};

mod ai_seo;
mod applications;
mod bulk;
mod canonical_redirect_handler;
mod cross_links;
mod diagnostics;
mod events;
mod meta;
mod redirects;
mod robots;
mod routing;
mod schema_validation;
mod sitemaps;
mod targets;
mod templates;

pub(crate) use canonical_redirect_handler::SeoCanonicalUrlRedirectHandler;

use std::sync::Arc;
use std::time::Instant;

use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::dto::{SeoAlternateLink, SeoModuleSettings, SeoOpenGraph};
use crate::entities::{self as seo_meta, meta_translation, seo_redirect};
use crate::{SeoError, SeoResult};
use rustok_api::locale::normalize_locale_code;
use rustok_api::{
    PortError, PortErrorKind, SharedStaticModuleSettingsReader, normalize_locale_tag,
};
use rustok_core::ModuleRuntimeExtensions;
use rustok_core::events::TransactionalEventBus;
#[cfg(test)]
use rustok_core::{MemoryTransport, ModuleRegistry};
use rustok_media_ports::MediaAssetReadPort;
use rustok_seo_targets::{
    SeoTargetCapabilityKind, SeoTargetRegistry, SeoTargetRegistryEntry, SeoTargetSlug,
    seo_target_registry_from_extensions,
};
use rustok_tenant_ports::{TenantReadFactory, TenantReadPort};

pub use applications::{
    SeoApplicationServices, SeoBulkService, SeoDefaultsAdminWriter, SeoMetadataService,
    SeoOperationsService, SeoRedirectService, SeoRoutingService, SeoSettingsService,
    SeoSitemapService, SharedSeoDefaultsAdminWriter,
};

const MODULE_SLUG: &str = "seo";
const REDIRECT_CACHE_MAX_WEIGHT_BYTES: u64 = 8 * 1024 * 1024;
const REDIRECT_CACHE_TTL_MAX_SECONDS: i32 = 86_400;
const SITEMAP_CHUNK_SIZE: usize = 500;
const MAX_SITEMAP_URLS: usize = 1_000_000;
pub(super) const SEO_HISTORY_RETENTION_DAYS: i64 = 90;
pub(super) const SEO_HISTORY_PRUNE_BATCH_SIZE: usize = 100;
const SEO_SETTINGS_KEYS: &[&str] = &[
    "submodule_redirects_enabled",
    "submodule_sitemaps_enabled",
    "submodule_canonical_enabled",
    "submodule_hreflang_enabled",
    "submodule_rich_snippets_enabled",
    "submodule_bulk_editor_enabled",
    "default_robots",
    "robots_txt_custom_content",
    "crawl_delay",
    "disallow_paths",
    "canonical_force_https",
    "canonical_trailing_slash_mode",
    "allowed_redirect_hosts",
    "allowed_canonical_hosts",
    "auto_redirect_on_slug_change",
    "redirect_cache_ttl_seconds",
    "sitemap_enabled",
    "sitemap_include_images",
    "sitemap_changefreq",
    "sitemap_priority",
    "sitemap_max_entries_per_file",
    "sitemap_submission_endpoints",
    "sitemap_exclude_patterns",
    "hreflang_enabled",
    "hreflang_in_sitemap",
    "x_default_locale",
    "rich_snippets_enabled",
    "organization_name",
    "organization_logo_url",
    "breadcrumbs_enabled",
    "searchbox_enabled",
    "og_site_name",
    "default_og_image_url",
    "twitter_card_type",
    "twitter_site_handle",
    "title_separator",
    "title_suffix",
    "meta_title_max_length",
    "meta_description_max_length",
    "template_defaults",
    "template_overrides",
];

pub(super) struct RedirectCacheEntry {
    pub(super) redirects: Arc<Vec<seo_redirect::Model>>,
    pub(super) loaded_at: Instant,
}

fn redirect_cache_entry_weight(_tenant_id: &Uuid, entry: &Arc<RedirectCacheEntry>) -> u32 {
    let redirects = &entry.redirects;
    let mut weight = std::mem::size_of::<(Uuid, u64)>()
        .saturating_add(std::mem::size_of::<Arc<Vec<seo_redirect::Model>>>())
        .saturating_add(std::mem::size_of::<Vec<seo_redirect::Model>>());
    for redirect in redirects.iter() {
        weight = weight
            .saturating_add(std::mem::size_of::<seo_redirect::Model>())
            .saturating_add(redirect.match_type.len())
            .saturating_add(redirect.source_pattern.len())
            .saturating_add(redirect.target_url.len());
    }
    weight.clamp(1, u32::MAX as usize) as u32
}

#[derive(Clone)]
pub(crate) struct SeoService {
    runtime_extensions: ModuleRuntimeExtensions,
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    registry: Arc<SeoTargetRegistry>,
    media_asset_read_port: Option<Arc<dyn MediaAssetReadPort>>,
    static_settings_reader: Option<SharedStaticModuleSettingsReader>,
    canonical_routes: Option<Arc<dyn rustok_content_ports::CanonicalRouteResolver>>,
    tenant_read_port: Option<Arc<dyn TenantReadPort>>,
}

#[derive(Clone)]
pub struct SeoMediaAssetReadProvider {
    port: Arc<dyn MediaAssetReadPort>,
}

impl SeoMediaAssetReadProvider {
    pub fn new(port: Arc<dyn MediaAssetReadPort>) -> Self {
        Self { port }
    }
    fn port(&self) -> Arc<dyn MediaAssetReadPort> {
        Arc::clone(&self.port)
    }
}

#[derive(Clone)]
struct LoadedMeta {
    meta: seo_meta::Model,
    translations: Vec<meta_translation::Model>,
}

#[derive(Clone)]
struct TargetState {
    target_kind: SeoTargetSlug,
    target_id: Uuid,
    requested_locale: Option<String>,
    effective_locale: String,
    title: String,
    description: Option<String>,
    canonical_path: String,
    alternates: Vec<SeoAlternateLink>,
    open_graph: SeoOpenGraph,
    structured_data: serde_json::Value,
    fallback_source: String,
    template_fields: std::collections::BTreeMap<String, String>,
}

impl SeoService {
    pub fn new(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        registry: Arc<SeoTargetRegistry>,
    ) -> Self {
        Self {
            runtime_extensions: ModuleRuntimeExtensions::default(),
            db,
            event_bus,
            registry,
            media_asset_read_port: None,
            static_settings_reader: None,
            canonical_routes: None,
            tenant_read_port: None,
        }
    }

    pub fn with_static_settings_reader(mut self, reader: SharedStaticModuleSettingsReader) -> Self {
        self.static_settings_reader = Some(reader);
        self
    }

    pub fn with_media_asset_read_port(mut self, port: Arc<dyn MediaAssetReadPort>) -> Self {
        self.media_asset_read_port = Some(port);
        self
    }

    pub fn with_tenant_read_port(mut self, port: Arc<dyn TenantReadPort>) -> Self {
        self.tenant_read_port = Some(port);
        self
    }

    /// Injects the canonical route resolver owned by content orchestration.
    /// SEO never queries Blog or Forum route tables itself.
    pub fn with_canonical_route_resolver(
        mut self,
        resolver: Arc<dyn rustok_content_ports::CanonicalRouteResolver>,
    ) -> Self {
        self.canonical_routes = Some(resolver);
        self
    }

    pub(crate) fn canonical_route_resolver(
        &self,
    ) -> SeoResult<Arc<dyn rustok_content_ports::CanonicalRouteResolver>> {
        self.canonical_routes
            .clone()
            .ok_or_else(|| SeoError::configuration("Canonical route resolver is not injected"))
    }

    pub fn from_runtime_extensions(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
        extensions: &ModuleRuntimeExtensions,
    ) -> SeoResult<Self> {
        let registry = seo_target_registry_from_extensions(extensions)
            .ok_or_else(|| SeoError::configuration("SEO target registry is not initialized"))?;
        let settings_reader = extensions
            .get::<SharedStaticModuleSettingsReader>()
            .cloned()
            .ok_or_else(|| {
                SeoError::configuration("SEO static settings reader is not initialized")
            })?;
        let canonical_routes = extensions
            .get::<rustok_content_ports::SharedCanonicalRouteResolver>()
            .cloned()
            .ok_or_else(|| {
                SeoError::configuration("Canonical route resolver is not initialized")
            })?;
        let tenant_factory = extensions
            .get::<TenantReadFactory<DatabaseConnection>>()
            .copied()
            .ok_or_else(|| {
                SeoError::configuration("Selected Tenant read provider is not initialized")
            })?;
        let tenant_read_port = (tenant_factory.0)(db.clone());
        let mut service = Self::new(db, event_bus, registry)
            .with_static_settings_reader(settings_reader)
            .with_canonical_route_resolver(canonical_routes.0)
            .with_tenant_read_port(tenant_read_port);
        service.runtime_extensions = extensions.clone();
        if let Some(provider) = extensions.get::<SeoMediaAssetReadProvider>() {
            Ok(service.with_media_asset_read_port(provider.port()))
        } else {
            Ok(service)
        }
    }

    #[cfg(test)]
    pub(crate) fn with_builtin_registry(
        db: DatabaseConnection,
        event_bus: TransactionalEventBus,
    ) -> Self {
        let reader =
            SharedStaticModuleSettingsReader(Arc::new(TestStaticSettingsReader { db: db.clone() }));
        let resolver =
            Arc::new(rustok_content_orchestration::OwnerCanonicalRouteResolver::new(db.clone()));
        let tenant_read_port = test_tenant_read_port(db.clone());
        Self::new(db, event_bus, built_in_target_registry())
            .with_static_settings_reader(reader)
            .with_canonical_route_resolver(resolver)
            .with_tenant_read_port(tenant_read_port)
    }

    #[cfg(test)]
    pub(crate) fn new_memory(db: DatabaseConnection) -> Self {
        Self::with_builtin_registry(
            db,
            TransactionalEventBus::new(Arc::new(MemoryTransport::new())),
        )
    }

    pub async fn is_enabled(&self, tenant_id: Uuid) -> SeoResult<bool> {
        let snapshot = self.static_settings_snapshot(tenant_id).await?;
        Ok(snapshot
            .and_then(|snapshot| snapshot.enabled)
            .unwrap_or(false))
    }

    /// Standalone library/test services have no host settings reader and historically treat the
    /// module as available. The server runtime always supplies the reader, so background jobs
    /// can fail closed when a tenant disables SEO after queueing work.
    pub(super) async fn runtime_module_enabled(&self, tenant_id: Uuid) -> SeoResult<bool> {
        if self.static_settings_reader.is_some() {
            self.is_enabled(tenant_id).await
        } else {
            Ok(true)
        }
    }

    /// Public SEO reads must not expose targets whose owner module is disabled for the
    /// tenant. Keep this decision on the host-composed static-settings port instead of
    /// making SEO reach into the owner module's persistence tables.
    pub(super) async fn owner_module_enabled(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> SeoResult<bool> {
        let Some(reader) = self.static_settings_reader.as_ref() else {
            // Standalone library services used by focused unit tests do not have the
            // host module-control-plane reader and historically treat providers as available.
            return Ok(true);
        };

        Ok(reader
            .settings(tenant_id, module_slug)
            .await
            .map_err(map_settings_port_error)?
            .and_then(|snapshot| snapshot.enabled)
            .unwrap_or(false))
    }

    pub async fn load_settings(&self, tenant_id: Uuid) -> SeoResult<SeoModuleSettings> {
        let Some(snapshot) = self.static_settings_snapshot(tenant_id).await? else {
            return Ok(SeoModuleSettings::default());
        };

        SeoSettingsService::decode_settings(snapshot.settings)
    }

    async fn static_settings_snapshot(
        &self,
        tenant_id: Uuid,
    ) -> SeoResult<Option<rustok_api::StaticModuleSettingsSnapshot>> {
        let Some(reader) = self.static_settings_reader.as_ref() else {
            return Ok(None);
        };

        reader
            .settings(tenant_id, MODULE_SLUG)
            .await
            .map_err(map_settings_port_error)
    }

    pub fn normalize_settings(mut settings: SeoModuleSettings) -> SeoModuleSettings {
        settings.default_robots = robots::normalize_robots(settings.default_robots.as_slice());
        settings.allowed_redirect_hosts =
            redirects::normalize_hosts(settings.allowed_redirect_hosts.as_slice());
        settings.allowed_canonical_hosts =
            redirects::normalize_hosts(settings.allowed_canonical_hosts.as_slice());
        settings.x_default_locale = settings
            .x_default_locale
            .as_deref()
            .and_then(normalize_locale_tag);
        settings.template_defaults = templates::normalize_rule_set(settings.template_defaults);
        settings.template_overrides = settings
            .template_overrides
            .into_iter()
            .filter_map(|(slug, rules)| {
                let normalized_slug = slug.trim().to_ascii_lowercase();
                if normalized_slug.is_empty() {
                    return None;
                }
                Some((normalized_slug, templates::normalize_rule_set(rules)))
            })
            .collect();
        settings.sitemap_submission_endpoints = sitemaps::normalize_sitemap_submission_endpoints(
            settings.sitemap_submission_endpoints.as_slice(),
        );

        settings.title_separator = if settings.title_separator.trim().is_empty() {
            " | ".to_string()
        } else {
            settings.title_separator
        };
        settings.title_suffix = settings
            .title_suffix
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        settings.meta_title_max_length = settings.meta_title_max_length.clamp(10, 200);
        settings.meta_description_max_length = settings.meta_description_max_length.clamp(20, 500);
        settings.sitemap_max_entries_per_file =
            settings.sitemap_max_entries_per_file.clamp(1, 50000);
        settings.redirect_cache_ttl_seconds = settings
            .redirect_cache_ttl_seconds
            .clamp(0, REDIRECT_CACHE_TTL_MAX_SECONDS);
        settings.crawl_delay = settings.crawl_delay.map(|delay| delay.clamp(0, 3600));
        settings.robots_txt_custom_content = settings
            .robots_txt_custom_content
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        settings.disallow_paths = settings
            .disallow_paths
            .into_iter()
            .filter_map(|p| {
                let sanitized = p
                    .trim()
                    .chars()
                    .filter(|character| *character != '\r' && *character != '\n')
                    .collect::<String>();
                if sanitized.is_empty() || !sanitized.starts_with('/') {
                    None
                } else {
                    Some(sanitized)
                }
            })
            .collect();
        settings.organization_name = settings
            .organization_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        settings.organization_logo_url = settings
            .organization_logo_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        settings.og_site_name = settings
            .og_site_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        settings.default_og_image_url = settings
            .default_og_image_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        settings.twitter_site_handle = settings
            .twitter_site_handle
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        settings.canonical_trailing_slash_mode = {
            let mode = settings
                .canonical_trailing_slash_mode
                .trim()
                .to_ascii_lowercase();
            match mode.as_str() {
                "always" | "never" | "preserve" => mode,
                _ => "never".to_string(),
            }
        };
        settings.sitemap_changefreq = {
            let freq = settings.sitemap_changefreq.trim().to_ascii_lowercase();
            match freq.as_str() {
                "always" | "hourly" | "daily" | "weekly" | "monthly" | "yearly" | "never" => freq,
                _ => "weekly".to_string(),
            }
        };
        settings.sitemap_priority = {
            let priority = settings.sitemap_priority.trim();
            match priority.parse::<f32>() {
                Ok(value) if value.is_finite() && (0.0..=1.0).contains(&value) => {
                    priority.to_string()
                }
                _ => "0.8".to_string(),
            }
        };
        settings.twitter_card_type = {
            let card = settings.twitter_card_type.trim().to_ascii_lowercase();
            match card.as_str() {
                "summary" | "summary_large_image" => card,
                _ => "summary_large_image".to_string(),
            }
        };
        settings.sitemap_exclude_patterns = settings
            .sitemap_exclude_patterns
            .into_iter()
            .filter_map(|p| {
                let trimmed = p.trim().to_string();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            })
            .collect();

        settings
    }

    pub fn target_registry_entries(
        &self,
        capability: Option<SeoTargetCapabilityKind>,
    ) -> Vec<SeoTargetRegistryEntry> {
        match capability {
            Some(capability) => self.registry.entries_with_capability(capability),
            None => self.registry.entries(),
        }
    }
}

#[cfg(test)]
struct TestStaticSettingsReader {
    db: DatabaseConnection,
}

#[cfg(test)]
#[async_trait::async_trait]
impl rustok_api::StaticModuleSettingsReader for TestStaticSettingsReader {
    async fn settings(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, rustok_api::PortError> {
        use sea_orm::{ConnectionTrait, DbBackend, Statement};
        let backend = self.db.get_database_backend();
        let statement = match backend {
            DbBackend::Postgres => Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT enabled, settings FROM tenant_modules WHERE tenant_id = $1 AND module_slug = $2 LIMIT 1",
                vec![tenant_id.into(), module_slug.into()],
            ),
            _ => Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT enabled, settings FROM tenant_modules WHERE tenant_id = ?1 AND module_slug = ?2 LIMIT 1",
                vec![tenant_id.into(), module_slug.into()],
            ),
        };
        let row = match self.db.query_one_raw(statement).await {
            Ok(Some(row)) => row,
            Ok(None) => return Ok(None),
            Err(error) => {
                return Err(rustok_api::PortError::unavailable(
                    "tests.static_settings_unavailable",
                    error.to_string(),
                ));
            }
        };
        let enabled: Option<bool> = row.try_get("", "enabled").unwrap_or(None);
        let encoded: String = row.try_get("", "settings").unwrap_or_default();
        let settings = if encoded.trim().is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_str(&encoded).unwrap_or_else(|_| serde_json::json!({}))
        };
        Ok(Some(rustok_api::StaticModuleSettingsSnapshot {
            enabled,
            settings,
        }))
    }
}

fn map_settings_port_error(error: PortError) -> SeoError {
    match error.kind {
        PortErrorKind::Unavailable | PortErrorKind::Timeout => SeoError::Database(
            sea_orm::DbErr::Custom("static module settings reader unavailable".to_string()),
        ),
        PortErrorKind::InvariantViolation => {
            SeoError::configuration("static module settings state is invalid")
        }
        PortErrorKind::Validation
        | PortErrorKind::NotFound
        | PortErrorKind::Conflict
        | PortErrorKind::Forbidden => {
            SeoError::configuration("static module settings read was rejected")
        }
    }
}

fn parse_persisted_settings(value: serde_json::Value) -> SeoResult<SeoModuleSettings> {
    let object = value
        .as_object()
        .ok_or_else(|| SeoError::configuration("persisted SEO settings must be a JSON object"))?;
    if let Some(unknown) = object
        .keys()
        .find(|key| !SEO_SETTINGS_KEYS.contains(&key.as_str()))
    {
        return Err(SeoError::configuration(format!(
            "unknown persisted SEO setting `{unknown}`"
        )));
    }

    let settings: SeoModuleSettings = serde_json::from_value(value).map_err(|error| {
        SeoError::configuration(format!("invalid persisted SEO settings: {error}"))
    })?;
    validate_persisted_settings(&settings)?;
    Ok(settings)
}

fn validate_persisted_settings(settings: &SeoModuleSettings) -> SeoResult<()> {
    if let Some(locale) = settings.x_default_locale.as_deref()
        && !locale.is_empty()
        && normalize_locale_tag(locale).is_none()
    {
        return Err(SeoError::configuration(format!(
            "invalid persisted SEO x_default_locale `{locale}`"
        )));
    }

    for (field, hosts) in [
        (
            "allowed_redirect_hosts",
            settings.allowed_redirect_hosts.as_slice(),
        ),
        (
            "allowed_canonical_hosts",
            settings.allowed_canonical_hosts.as_slice(),
        ),
    ] {
        for host in hosts {
            validate_settings_host(host, field)?;
        }
    }

    for slug in settings.template_overrides.keys() {
        if slug.trim().is_empty() {
            return Err(SeoError::configuration(
                "persisted SEO template override slug must not be empty",
            ));
        }
    }

    for endpoint in &settings.sitemap_submission_endpoints {
        validate_sitemap_submission_endpoint(endpoint)?;
    }

    Ok(())
}

fn validate_settings_host(value: &str, field: &str) -> SeoResult<()> {
    let host = value.trim().trim_end_matches('.');
    if host.is_empty()
        || host.chars().any(char::is_whitespace)
        || host.contains("://")
        || ['/', '?', '#', '@']
            .iter()
            .any(|marker| host.contains(*marker))
    {
        return Err(SeoError::configuration(format!(
            "invalid persisted SEO {field} entry `{value}`"
        )));
    }
    let parsed = url::Url::parse(format!("https://{host}").as_str()).map_err(|_| {
        SeoError::configuration(format!("invalid persisted SEO {field} entry `{value}`"))
    })?;
    if parsed.host_str().is_none() || parsed.path() != "/" {
        return Err(SeoError::configuration(format!(
            "invalid persisted SEO {field} entry `{value}`"
        )));
    }
    Ok(())
}

fn validate_sitemap_submission_endpoint(value: &str) -> SeoResult<()> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| {
        SeoError::configuration(format!(
            "invalid persisted SEO sitemap submission endpoint `{value}`"
        ))
    })?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.host_str().is_none()
    {
        return Err(SeoError::configuration(format!(
            "invalid persisted SEO sitemap submission endpoint `{value}`"
        )));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn test_owner_runtime_extensions() -> ModuleRuntimeExtensions {
    ModuleRegistry::new()
        .register(rustok_tenant::TenantModule)
        .register(rustok_pages::PagesModule)
        .register(rustok_product::ProductModule)
        .register(rustok_blog::BlogModule)
        .register(rustok_forum::ForumModule)
        .build_runtime_extensions()
        .expect("SEO test owners should register through the module registry")
}

#[cfg(test)]
fn test_tenant_read_port(db: DatabaseConnection) -> Arc<dyn TenantReadPort> {
    let extensions = ModuleRegistry::new()
        .register(rustok_tenant::TenantModule)
        .build_runtime_extensions()
        .expect("Tenant owner registration");
    (extensions
        .get::<TenantReadFactory<DatabaseConnection>>()
        .unwrap()
        .0)(db)
}

#[cfg(test)]
fn built_in_target_registry() -> Arc<SeoTargetRegistry> {
    seo_target_registry_from_extensions(&test_owner_runtime_extensions())
        .expect("SEO test owners should publish the SEO target registry")
}

pub(super) fn trimmed_option(value: Option<String>) -> Option<String> {
    value
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
}

pub(super) fn normalize_effective_locale(locale: &str, fallback_locale: &str) -> SeoResult<String> {
    normalize_locale_tag(locale)
        .or_else(|| normalize_locale_code(locale))
        .or_else(|| normalize_locale_tag(fallback_locale))
        .ok_or_else(|| SeoError::validation("invalid locale"))
}

pub(super) fn normalize_route(route: &str) -> SeoResult<String> {
    let route = route.trim();
    if route.is_empty() {
        return Err(SeoError::validation("route must not be empty"));
    }
    if route.len() > 512 {
        return Err(SeoError::validation("route must be <= 512 chars"));
    }
    if !route.starts_with('/') {
        return Err(SeoError::validation("route must start with `/`"));
    }
    if route.starts_with("//") {
        return Err(SeoError::validation(
            "route must not be a protocol-relative URL",
        ));
    }
    if route.chars().any(char::is_whitespace) {
        return Err(SeoError::validation("route must not contain whitespace"));
    }
    Ok(route.to_string())
}

#[cfg(test)]
mod settings_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn persisted_settings_accept_valid_payload() {
        let settings = parse_persisted_settings(json!({
            "default_robots": ["index", "follow"],
            "sitemap_enabled": false
        }))
        .expect("valid settings should load");

        assert_eq!(settings.default_robots, vec!["index", "follow"]);
        assert!(!settings.sitemap_enabled);
    }

    #[test]
    fn admin_defaults_preserve_other_settings_and_match_manifest_shape() {
        let mut current = serde_json::to_value(SeoModuleSettings {
            organization_name: Some("Existing organization".into()),
            submodule_redirects_enabled: false,
            ..SeoModuleSettings::default()
        })
        .unwrap();
        current["crawl_delay"] = json!(null); // legacy optional representation
        let patch = SeoSettingsService::apply_admin_defaults(
            current,
            SeoModuleSettings {
                sitemap_enabled: false,
                template_defaults: crate::SeoTemplateRuleSet {
                    title: Some("New title".into()),
                    ..Default::default()
                },
                ..SeoModuleSettings::default()
            },
        )
        .unwrap();

        assert_eq!(patch["submodule_redirects_enabled"], false);
        assert_eq!(patch["organization_name"], "Existing organization");
        assert_eq!(patch["sitemap_enabled"], false);
        assert_eq!(patch["template_defaults"], json!({"title":"New title"}));
        assert!(!patch.as_object().unwrap().contains_key("crawl_delay"));
        assert_eq!(patch["x_default_locale"], "");
        let decoded = SeoSettingsService::decode_settings(patch).unwrap();
        assert_eq!(decoded.x_default_locale, None);
        assert_eq!(
            decoded.organization_name.as_deref(),
            Some("Existing organization")
        );
    }

    #[test]
    fn admin_defaults_reject_invalid_locale_before_saving() {
        let result = SeoSettingsService::apply_admin_defaults(
            json!({}),
            SeoModuleSettings {
                x_default_locale: Some("not a locale".into()),
                ..SeoModuleSettings::default()
            },
        );
        assert!(result.is_err());
    }

    #[test]
    fn persisted_settings_reject_malformed_field_types() {
        let error = parse_persisted_settings(json!({
            "sitemap_enabled": "yes"
        }))
        .expect_err("invalid settings must not silently fall back to defaults");

        assert!(error.to_string().contains("invalid persisted SEO settings"));
    }

    #[test]
    fn persisted_settings_reject_unknown_fields() {
        let error = parse_persisted_settings(json!({
            "sitemap_enabeld": false
        }))
        .expect_err("typoed settings must not silently use defaults");

        assert!(error.to_string().contains("unknown persisted SEO setting"));
        assert!(error.to_string().contains("sitemap_enabeld"));
    }

    #[test]
    fn persisted_settings_reject_invalid_semantic_values() {
        for value in [
            json!({"x_default_locale": "not a locale"}),
            json!({"allowed_redirect_hosts": ["https://example.com/path"]}),
            json!({"sitemap_submission_endpoints": ["file:///tmp/sitemap"]}),
            json!({"template_overrides": {" ": {}}}),
        ] {
            assert!(parse_persisted_settings(value).is_err());
        }
    }

    #[test]
    fn persisted_settings_reject_non_object_payload() {
        let error = parse_persisted_settings(json!(["index", "follow"]))
            .expect_err("settings root must remain a JSON object");

        assert!(error.to_string().contains("must be a JSON object"));
    }
}

#[cfg(test)]
mod cache_weight_tests {
    use super::*;
    use chrono::Utc;

    fn redirect(source_pattern: String) -> seo_redirect::Model {
        let now = Utc::now().fixed_offset();
        seo_redirect::Model {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            match_type: "exact".to_string(),
            source_pattern,
            target_url: "/target".to_string(),
            status_code: 301,
            expires_at: None,
            is_active: true,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn redirect_cache_weight_accounts_for_dynamic_routes() {
        let tenant_id = Uuid::new_v4();
        let short = Arc::new(RedirectCacheEntry {
            redirects: Arc::new(vec![redirect("/a".to_string())]),
            loaded_at: Instant::now(),
        });
        let long = Arc::new(RedirectCacheEntry {
            redirects: Arc::new(vec![redirect(format!("/{}", "x".repeat(2_048)))]),
            loaded_at: Instant::now(),
        });

        assert!(
            redirect_cache_entry_weight(&tenant_id, &long)
                > redirect_cache_entry_weight(&tenant_id, &short)
        );
    }
}

/// Durable cursor for the transactionally persisted SEO redirect delivery log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeoRedirectCacheCursor {
    pub created_at: chrono::DateTime<chrono::FixedOffset>,
    pub id: Uuid,
}

/// One persisted redirect transition that requires tenant-local cache invalidation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeoRedirectCacheChange {
    pub tenant_id: Uuid,
    pub cursor: SeoRedirectCacheCursor,
}

/// Count all persisted redirect delivery rows.
///
/// The delivery log is append-only in runtime code. Reconciliation compares this independent
/// count with cursor-ordered rows processed since the previous poll. A mismatch detects a late or
/// out-of-order commit whose timestamp/UUID sorts behind the current cursor and forces a safe full
/// cache clear plus cursor reseed.
pub async fn redirect_cache_change_count(db: &DatabaseConnection) -> SeoResult<u64> {
    use sea_orm::PaginatorTrait as _;

    crate::entities::seo_event_delivery::Entity::find()
        .filter(crate::entities::seo_event_delivery::Column::SourceKind.eq("redirect"))
        .count(db)
        .await
        .map_err(SeoError::from)
}

/// Read the newest persisted redirect delivery cursor.
///
/// Callers should read this cursor before clearing the complete process-local redirect cache on
/// startup. Any transaction committed after the returned cursor can then be consumed with
/// [`redirect_cache_changes_after`] without leaving a startup race.
pub async fn latest_redirect_cache_cursor(
    db: &DatabaseConnection,
) -> SeoResult<Option<SeoRedirectCacheCursor>> {
    use sea_orm::QueryOrder as _;

    crate::entities::seo_event_delivery::Entity::find()
        .filter(crate::entities::seo_event_delivery::Column::SourceKind.eq("redirect"))
        .order_by_desc(crate::entities::seo_event_delivery::Column::CreatedAt)
        .order_by_desc(crate::entities::seo_event_delivery::Column::Id)
        .one(db)
        .await
        .map(|row| {
            row.map(|row| SeoRedirectCacheCursor {
                created_at: row.created_at,
                id: row.id,
            })
        })
        .map_err(SeoError::from)
}

/// Read a bounded ordered page of redirect transitions after the supplied durable cursor.
pub async fn redirect_cache_changes_after(
    db: &DatabaseConnection,
    cursor: Option<&SeoRedirectCacheCursor>,
    limit: u64,
) -> SeoResult<Vec<SeoRedirectCacheChange>> {
    use sea_orm::{Condition, QueryOrder as _, QuerySelect as _};

    let mut query = crate::entities::seo_event_delivery::Entity::find()
        .filter(crate::entities::seo_event_delivery::Column::SourceKind.eq("redirect"));

    if let Some(cursor) = cursor {
        let created_at = cursor.created_at;
        query = query.filter(
            Condition::any()
                .add(crate::entities::seo_event_delivery::Column::CreatedAt.gt(created_at))
                .add(
                    Condition::all()
                        .add(crate::entities::seo_event_delivery::Column::CreatedAt.eq(created_at))
                        .add(crate::entities::seo_event_delivery::Column::Id.gt(cursor.id)),
                ),
        );
    }

    query
        .order_by_asc(crate::entities::seo_event_delivery::Column::CreatedAt)
        .order_by_asc(crate::entities::seo_event_delivery::Column::Id)
        .limit(limit.clamp(1, 1_000))
        .all(db)
        .await
        .map(|rows| {
            rows.into_iter()
                .map(|row| SeoRedirectCacheChange {
                    tenant_id: row.tenant_id,
                    cursor: SeoRedirectCacheCursor {
                        created_at: row.created_at,
                        id: row.id,
                    },
                })
                .collect()
        })
        .map_err(SeoError::from)
}

/// Invalidate one tenant's process-local redirect cache.
pub async fn invalidate_redirect_cache(tenant_id: Uuid) {
    redirects::REDIRECT_CACHES.invalidate(tenant_id).await;
}

/// Invalidate every process-local redirect cache entry during startup or cursor recovery.
pub async fn invalidate_all_redirect_cache() {
    redirects::REDIRECT_CACHES.invalidate_all().await;
}

#[cfg(test)]
mod redirect_cache_cursor_tests {
    use super::*;
    use chrono::TimeZone as _;

    #[test]
    fn cursor_orders_timestamp_before_uuid_tiebreaker() {
        let at = chrono::FixedOffset::east_opt(0)
            .unwrap()
            .with_ymd_and_hms(2026, 7, 16, 0, 0, 0)
            .single()
            .unwrap();
        let first = SeoRedirectCacheCursor {
            created_at: at,
            id: Uuid::from_u128(1),
        };
        let second = SeoRedirectCacheCursor {
            created_at: at,
            id: Uuid::from_u128(2),
        };

        assert_ne!(first, second);
        assert!(first.id < second.id);
    }
}
